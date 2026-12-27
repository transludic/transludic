//! Bounded indirect-call promotion. Image data and callback literals are
//! hints only. Test the actual target and the runtime's resolved cache entry
//! before entering an inlined body. A miss always takes normal dispatch.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[path = "llvm_callbacks.rs"]
mod callbacks;
pub use callbacks::Callbacks;

pub(super) type Sites<'a> = BTreeMap<usize, Vec<&'a Region>>;

/// The selected inlinable bodies for each caller and call site.
#[derive(Default)]
pub struct Indirect<'a> {
    /// The text is for wasm alone (tc --target wasm): shared words are read with plain loads
    /// (`shared_load`). Off, it does for every target.
    pub wasm: bool,
    /// Emit software TSO memory ordering on escaped guest accesses for weakly-ordered targets
    /// (ARM64, Wasm32; `#2847`). Off for x86-64 (hardware TSO).
    pub tso: bool,
    /// Flat-DOS Mode X (`tc --vga-planar`, issue #2852): guard guest memory accesses against the
    /// `0xA0000..0xB0000` VGA planar window when `@tcir_vga_planar_active != 0`. Off for all
    /// Win32 and non-planar DOS modules (zero extra IR).
    pub vga_planar: bool,
    /// tc's Rust-mode plans, indexed by function and then block PC.
    pub depths: Option<&'a HashMap<u32, HashMap<u32, usize>>>,
    pub(super) sites: HashMap<u32, Sites<'a>>,
    /// Guest call instruction -> checked dispatch shim. Unlike the static
    /// promotions these do not require the target body in the caller.
    pub(super) profiled: HashMap<u32, String>,
    /// Guest call instruction -> the targets `bind_profile` took for it. A body calls each one
    /// directly where the target is that (llvm_body.rs `call_registers`); no shim.
    pub(super) predicted: HashMap<u32, Vec<u32>>,
    /// Statically resolved IAT call sites (`call [iat_slot]`): call instruction PC ->
    /// `(expected_thunk_pc, iat_table_index)`. Verified against the loaded IAT value before
    /// invoking `@tr_via_iat`; overwritten/hooked slots fall back to `@tr_via`.
    pub iat_calls: HashMap<u32, (u32, u32)>,
    pub(super) dead_returns: BTreeSet<u32>,
    pub(super) summaries: HashMap<u32, abi::Summary>,
    pub(super) signatures: HashMap<u32, abi::Signature>,
    /// The form of every module's guest addresses. tc picks Flat only
    /// for a module that meets its conditions (ranges::guest_ptr).
    pub addresses: Addresses,
    /// Provably immutable guest address ranges (non-writable mapped PE sections
    /// excluding headers, relocs, IAT, and writable/SMC ranges, only when the image
    /// cannot call VirtualProtect). Non-volatile loads proved inside one range get
    /// `!invariant.load !{}`.
    pub ro_ranges: Vec<std::ops::Range<u32>>,
    /// Function -> the pcs it can be entered at from outside (tc codegen/kept.rs); without
    /// this list, or without the function in it, at each of its blocks.
    pub kept: Option<HashMap<u32, BTreeSet<u32>>>,
    /// Optional separate kept-entry map for depth-checked targets (wasm32 and portable `.ll`:
    /// outermost loop headers + recursive-function returns). Falls back to `kept` when `None`.
    pub kept_wasm: Option<HashMap<u32, BTreeSet<u32>>>,
    /// The functions that leave the flags word in the CPU state at an ordinary return (tc
    /// codegen/callflags.rs); None: every one does.
    pub(super) returns_flags: Option<BTreeSet<u32>>,
    /// The functions that read the flags they are entered with; None: every one may.
    pub(super) reads_flags: Option<BTreeSet<u32>>,
    /// Indirect (table) call PCs whose returned flags are read: caller zeroes `ret_flags_esp`
    /// before the call and verifies `ret_flags_esp == esp` on return.
    pub(super) pointer_flag_calls: BTreeSet<u32>,
    /// Return address -> call instruction PC for every call in `pointer_flag_calls`: checked
    /// on trampoline-resumed entries.
    pub(super) pointer_flag_resumes: BTreeMap<u32, u32>,
    /// Functions that may return flags through a call in `pointer_flag_calls`: store post-`ret`
    /// ESP into `ret_flags_esp` at `ret`.
    pub(super) pointer_returns_flags: BTreeSet<u32>,
    /// Which dwords of the vector registers each function hands over at its calls and ways out;
    /// None, or a function not in it: all of them.
    pub words: Option<std::collections::BTreeMap<u32, crate::facts::words::Words>>,
    /// The words of each function's frame that no pointer reaches (llvm_frame.rs); None, or a
    /// function not in it: every access may be to any of them.
    pub frames: Option<BTreeMap<u32, crate::facts::frame::Frame>>,
    /// The functions with an instruction that writes the direction flag (tc callflags.rs): what
    /// they do about it is llvm_body.rs `hand_flags`.
    pub direction: BTreeSet<u32>,
    pub bodies: BodyFacts,
    /// The row of the x86-64 modules (llvm_body.rs's form; tc always sets it, and writes the
    /// wasm32 modules in that form too). None: the portable form, the registers in the state.
    pub registers: Option<&'static crate::calls::Row>,
    /// Module coverage byte array symbol name (`tcir_cov_<hash>`) when `TC_COVERAGE` is active.
    pub cov_sym: Option<String>,
}

fn constant(b: &Block, v: V) -> Option<u32> {
    match b.ops[v as usize] {
        Op::Const(n) => Some(n),
        _ => None,
    }
}

/// A reference to an array of pointers or an array of small vtables:
/// base + (index << k). The table can change after translation.
fn table(b: &Block, addr: V) -> Option<(u32, u32)> {
    let Op::Bin(Bin::Add, base, index) = b.ops[addr as usize] else {
        return None;
    };
    let Op::Bin(Bin::Shl, _, shift) = b.ops[index as usize] else {
        return None;
    };
    let k = constant(b, shift)?;
    if !(2..=5).contains(&k) {
        return None;
    }
    Some((constant(b, base)?, 1 << k))
}

/// An indexed pointer load, or a constant slot in a possible vtable.
/// For the latter, look for table initializers in the same function.
fn sources(r: &Region, b: &Block, addr: V) -> Vec<(u32, u32)> {
    if let Some((base, 4)) = table(b, addr) {
        return vec![(base, 4)];
    }
    let (vtable, offset) = match b.ops[addr as usize] {
        Op::Bin(Bin::Add, v, k) => (v, constant(b, k).unwrap_or(u32::MAX)),
        _ => (addr, 0),
    };
    let mut result = Vec::new();
    if offset < 32 && matches!(b.ops[vtable as usize], Op::Load { size: 4, .. }) {
        for block in &r.blocks {
            for i in 0..block.ops.len() {
                if let Some((base, stride)) = table(block, i as V)
                    && stride > 4
                    && offset < stride
                    && let Some(start) = base.checked_add(offset)
                {
                    result.push((start, stride));
                }
            }
        }
    }
    result
}

/// An object member accessed through a register or a loaded vtable.
/// Displacements are hints only. Ignore stack pushes and absolute stores.
fn field(b: &Block, v: V) -> Option<(V, u32)> {
    let (base, offset) = match b.ops[v as usize] {
        Op::Bin(Bin::Add, x, y) => (x, constant(b, y)?),
        _ => (v, 0),
    };
    (offset < 32
        && offset % 4 == 0
        && matches!(
            b.ops[base as usize],
            Op::Param(0..=5 | 7) | Op::Load { size: 4, .. }
        ))
    .then_some((base, offset))
}

/// Constructors often install a literal callback or a pointer to a
/// vtable. The receiver may move to a different register before the loop.
/// Collect possible initial values by field displacement. The actual
/// target and its dispatch-cache binding are still checked at the call.
fn initializers(r: &Region) -> BTreeMap<u32, BTreeSet<u32>> {
    let mut fields = BTreeMap::<u32, BTreeSet<u32>>::new();
    for b in &r.blocks {
        for op in &b.ops {
            if let Op::Store {
                size: 4, addr, val, ..
            } = *op
                && let Some(value) = constant(b, val)
                && let Some((_, offset)) = field(b, addr)
            {
                fields.entry(offset).or_default().insert(value);
            }
        }
    }
    fields
}

/// Recognize a stack or frame displacement, including pushes since the
/// beginning of this block. Only used to choose guarded callback hints.
fn stack_slot(b: &Block, mut v: V) -> bool {
    for _ in 0..8 {
        match b.ops[v as usize] {
            Op::Param(6 | 7) => return true,
            Op::Bin(Bin::Add | Bin::Sub | Bin::And, base, offset)
                if constant(b, offset).is_some() =>
            {
                v = base
            }
            _ => return false,
        }
    }
    false
}

/// A larger integer callback can run a loop or call other functions.
/// Its real depth stays materialized throughout the inline copy. Restrict
/// calls to direct, nonrecursive targets invoked via their normal shims.
fn object_callback(r: &Region) -> Option<usize> {
    let cost = r.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
    if r.split
        || r.hooked
        || r.blocks.len() > 32
        || cost > 1024
        || !r.entries.iter().any(|&(pc, _)| pc == r.pc)
    {
        return None;
    }
    for b in &r.blocks {
        for op in &b.ops {
            match op {
                Op::Const(_)
                | Op::Param(_)
                | Op::Bin(..)
                | Op::Popcnt(_)
                | Op::Eqz(_)
                | Op::Select(..)
                | Op::Load { .. }
                | Op::Store { .. } => {}
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.poll.is_none() => {}
                Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_RET => {}
                Op::Call(c) if c.cont.is_some() && constant(b, c.exit.pc)? != r.pc => {}
                _ => return None,
            }
        }
    }
    Some(cost)
}

impl<'a> Indirect<'a> {
    /// The kept entries of `r`, or None when it keeps them all.
    pub(super) fn entries_of(&self, r: &Region) -> Option<BTreeSet<u32>> {
        self.kept.as_ref()?.get(&r.pc).cloned()
    }

    /// The kept entries of `r` for depth-checked targets (wasm32 / portable `.ll`), falling back
    /// to `kept` when `kept_wasm` is unset.
    pub(super) fn entries_of_wasm(&self, r: &Region) -> Option<BTreeSet<u32>> {
        self.kept_wasm
            .as_ref()
            .or(self.kept.as_ref())?
            .get(&r.pc)
            .cloned()
    }

    /// Only `marks` store the flags they return with: nothing reads any other's.
    pub fn return_flags(&mut self, marks: BTreeSet<u32>) {
        self.returns_flags = Some(marks);
    }

    /// Only `marks` read the flags they are entered with: a direct call hands them to no other
    /// function. An entry in values (`abi::Signature`) has no place for them.
    pub fn read_flags(&mut self, marks: BTreeSet<u32>) {
        self.signatures.retain(|pc, _| !marks.contains(pc));
        self.reads_flags = Some(marks);
    }

    /// Record pointer/table calls whose returned flags are read, their resume addresses
    /// (`next_ip -> call_at`), and the callees that may return flags through them (issue 3130).
    pub fn pointer_flags(
        &mut self,
        calls: BTreeSet<u32>,
        resumes: BTreeMap<u32, u32>,
        callees: BTreeSet<u32>,
    ) {
        self.pointer_flag_calls = calls;
        self.pointer_flag_resumes = resumes;
        self.pointer_returns_flags = callees;
    }

    pub fn new(regions: &'a [Region], image: &[u8], available: impl Fn(u32) -> bool) -> Self {
        let mut plan = Self::default();
        // H322: compute single-region stack cleanups once per function for H281/H319 lookups.
        for r in regions {
            if let Some(p) = body::direct_ret_pop(r) {
                plan.bodies.ret_pop.insert(r.pc, p);
            }
        }
        let ret_pop = |t: u32| plan.bodies.ret_pop.get(&t).copied();
        let leaves: HashMap<_, _> = regions
            .iter()
            .filter_map(|r| {
                if !leaf::eligible(r) && !leaf::guarded(r, &ret_pop) {
                    return None;
                }
                let cost = r.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
                (cost <= 256 && available(r.pc)).then_some((r.pc, (cost, r)))
            })
            .collect();
        // A caller can construct several objects before calling a loop
        // that dispatches through a common field. Keep the hints local
        // to direct callers. An unrelated object may use the same offset.
        let mut installed = HashMap::<(u32, u32), BTreeSet<u32>>::new();
        let objects: HashMap<_, _> = regions
            .iter()
            .filter_map(|r| {
                let cost = object_callback(r)?;
                available(r.pc).then_some((r.pc, (cost, r)))
            })
            .collect();
        // A callback is often passed as an immediate, then forwarded
        // through a stack argument by a small wrapper.
        let mut callbacks = HashMap::<u32, BTreeSet<u32>>::new();
        let mut forwards = Vec::new();
        let mut direct = BTreeSet::new();
        for r in regions {
            let mut fields = Vec::new();
            if r.blocks.len() <= 64 {
                for (off, values) in initializers(r) {
                    for pc in values {
                        if objects.contains_key(&pc) {
                            fields.push((off, pc));
                        }
                    }
                }
            }
            for b in &r.blocks {
                let Some(Op::Call(c)) = b.ops.last() else {
                    continue;
                };
                let Some(dst) = constant(b, c.exit.pc) else {
                    continue;
                };
                if c.cont.is_some() {
                    direct.insert(dst);
                }
                for &(offset, pc) in &fields {
                    if pc != dst {
                        installed.entry((dst, offset)).or_default().insert(pc);
                    }
                }
                if c.flags_dead && c.cont.is_some() && available(dst) {
                    plan.dead_returns.insert(dst);
                }
                let mut forward = false;
                for op in &b.ops {
                    let Op::Store {
                        size: 4, val, addr, ..
                    } = *op
                    else {
                        continue;
                    };
                    match b.ops[val as usize] {
                        Op::Const(pc) if leaves.contains_key(&pc) => {
                            callbacks.entry(dst).or_default().insert(pc);
                        }
                        Op::Load {
                            size: 4, addr: src, ..
                        } if stack_slot(b, src) && stack_slot(b, addr) => {
                            forward = true;
                        }
                        _ => {}
                    }
                }
                if forward && dst != r.pc {
                    forwards.push((r.pc, dst));
                }
            }
        }
        // A shared sort routine can pass either of two comparators to
        // its small-array helper. Bound both the number of candidates
        // and forwarding depth, independent of function order.
        for _ in 0..2 {
            let mut next = Vec::new();
            for &(from, to) in &forwards {
                if let Some(hints) = callbacks.get(&from)
                    && hints.len() <= 2
                {
                    next.extend(hints.iter().map(|&pc| (to, pc)));
                }
            }
            for (to, pc) in next {
                callbacks.entry(to).or_default().insert(pc);
            }
        }
        for r in regions {
            let callback = callbacks.get(&r.pc);
            if r.split
                || r.blocks.len() > 128
                || (r.blocks.len() > 64 && callback.is_none())
                || r.blocks
                    .iter()
                    .flat_map(|b| &b.ops)
                    .any(|o| matches!(o, Op::Count(_) | Op::Cov { .. }))
            {
                continue;
            }
            let fields = initializers(r);
            let mut budget = 2048;
            let mut object_budget = 3072;
            for (bi, b) in r.blocks.iter().enumerate() {
                let Some(Op::Call(c)) = b.ops.last() else {
                    continue;
                };
                let mut candidates = BTreeSet::new();
                let mut member = None;
                let (mut pool, mut remaining) = (&leaves, &mut budget);
                match b.ops[c.exit.pc as usize] {
                    Op::Param(_) => {
                        if let Some(cb) = callback {
                            candidates.extend(cb);
                        }
                    }
                    Op::Load { size: 4, addr, .. } => {
                        if let Some(cb) = callback
                            && stack_slot(b, addr)
                        {
                            candidates.extend(cb);
                        }
                        if let Some((base, offset)) = field(b, addr) {
                            member = Some(offset);
                            if let Some(values) = fields.get(&offset) {
                                candidates.extend(
                                    values.iter().filter(|pc| leaves.contains_key(*pc)).copied(),
                                );
                            }
                            if let Op::Load {
                                size: 4,
                                addr: receiver,
                                ..
                            } = b.ops[base as usize]
                                && let Some((_, member)) = field(b, receiver)
                                && let Some(tables) = fields.get(&member)
                            {
                                for &table in tables {
                                    if let Some(slot) = table.checked_add(offset)
                                        && let Some(bytes) = image
                                            .get(slot as usize..)
                                            .and_then(|p| p.first_chunk::<4>())
                                    {
                                        let pc = u32::from_le_bytes(*bytes);
                                        if leaves.contains_key(&pc) {
                                            candidates.insert(pc);
                                        }
                                    }
                                }
                            }
                        }
                        for (start, stride) in sources(r, b, addr) {
                            let Some(data) = image.get(start as usize..) else {
                                continue;
                            };
                            for bytes in data.windows(4).step_by(stride as usize).take(8) {
                                let pc = u32::from_le_bytes(bytes.try_into().unwrap());
                                if !leaves.contains_key(&pc) {
                                    break;
                                }
                                candidates.insert(pc);
                            }
                        }
                    }
                    _ => continue,
                }
                // Restrict speculation on larger callbacks to a short
                // local list and a loop covering the indirect call.
                if candidates.is_empty()
                    && c.cont.is_some()
                    && let Some(off) = member
                    && let Some(hints) = installed.get(&(r.pc, off))
                    && hints.len() <= 4
                    && r.blocks[bi..].iter().flat_map(|b| &b.ops).any(|op| {
                        matches!(op, Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                            if (e.to as usize) <= bi)
                    })
                {
                    pool = &objects;
                    remaining = &mut object_budget;
                    candidates.extend(hints);
                }
                // Direct sites have a separate inlining budget. Adding a
                // body here must not promote unbounded direct calls to it.
                candidates.retain(|&pc| {
                    !r.blocks.iter().any(|b| {
                        matches!(b.ops.last(), Some(Op::Call(c))
                            if constant(b, c.exit.pc) == Some(pc))
                    })
                });
                if candidates.is_empty() || candidates.len() > 8 {
                    continue;
                }
                let cost = candidates.iter().map(|pc| pool[pc].0).sum::<usize>();
                if cost > *remaining {
                    continue;
                }
                *remaining -= cost;
                if c.flags_dead && c.cont.is_some() {
                    plan.dead_returns.extend(&candidates);
                }
                let bodies = candidates.into_iter().map(|pc| pool[&pc].1).collect();
                plan.sites.entry(r.pc).or_default().insert(bi, bodies);
            }
        }
        for r in regions {
            if r.hooked {
                plan.dead_returns.remove(&r.pc);
            }
            if direct.contains(&r.pc)
                && available(r.pc)
                && let Some(summary) = abi::summary(r)
            {
                plan.summaries.insert(r.pc, summary);
            }
        }
        plan.signatures = abi::signatures(regions, &plan.summaries, &available, &|t| {
            plan.bodies.ret_pop.get(&t).copied()
        });
        plan
    }

    /// Resolve hints (`Callbacks::sites`, a profile) only at ordinary, still-indirect call sites.
    /// They can be wrong, stale or from a different program. The named shim
    /// must validate the current binding and dispatch normally on a miss.
    pub fn bind_profile(
        &mut self,
        regions: &[Region],
        hints: &HashMap<u32, Vec<u32>>,
        available: impl Fn(u32) -> bool,
    ) -> BTreeMap<Vec<u32>, String> {
        let mut shims = BTreeMap::new();
        self.profiled.clear();
        self.predicted.clear();
        if hints.is_empty() {
            return shims;
        }
        for r in regions.iter().filter(|r| !r.split) {
            let sites = self.sites.get(&r.pc);
            for (bi, b) in r.blocks.iter().enumerate() {
                let Some(Op::Call(c)) = b.ops.last() else {
                    continue;
                };
                if c.cont.is_none()
                    || constant(b, c.exit.pc).is_some()
                    || sites.is_some_and(|s| s.contains_key(&bi))
                {
                    continue;
                }
                let Some(targets) = hints.get(&c.exit.at) else {
                    continue;
                };
                let pcs: Vec<_> = targets
                    .iter()
                    .copied()
                    .filter(|&pc| available(pc))
                    .collect();
                if pcs.is_empty() {
                    continue;
                }
                self.predicted.insert(c.exit.at, pcs.clone());
                let name = shims.entry(pcs).or_insert_with_key(|pcs| {
                    // Not `tcip`: with one target that is the name of a loop's own copy of
                    // the callee (`@tcip_X`, llvm.rs), which the same module can have, and
                    // opt refuses a module that has a name twice (deusex-web issue 2965).
                    let mut s = String::from("tcig");
                    for pc in pcs {
                        let _ = write!(s, "_{pc:x}");
                    }
                    s
                });
                self.profiled.insert(c.exit.at, name.clone());
            }
        }
        shims
    }

    /// The targets predicted for each call through a pointer in `r`, by call instruction: the
    /// bodies chosen for its sites (`sites`) and the hints `bind_profile` took, each once.
    pub(super) fn predictions(&self, r: &Region) -> HashMap<u32, Vec<u32>> {
        let mut out = HashMap::new();
        let chosen = self.sites.get(&r.pc);
        for (bi, b) in r.blocks.iter().enumerate() {
            let Some(Op::Call(c)) = b.ops.last() else {
                continue;
            };
            let bodies = chosen.and_then(|s| s.get(&bi)).into_iter().flatten();
            let hints = self.predicted.get(&c.exit.at).into_iter().flatten();
            let mut pcs: Vec<u32> = Vec::new();
            for pc in bodies.map(|l| l.pc).chain(hints.copied()) {
                if !pcs.contains(&pc) {
                    pcs.push(pc);
                }
            }
            if !pcs.is_empty() {
                out.insert(c.exit.at, pcs);
            }
        }
        out
    }

    pub fn targets(&self) -> BTreeSet<u32> {
        self.sites
            .values()
            .flat_map(|m| m.values().flatten().map(|r| r.pc))
            .collect()
    }
}

/// Reuse a positive cache check only within a single invocation of a loop.
/// The dispatch cache belongs to this Context, disjoint from guest memory
/// and CPU state. Reject polls and helpers that can call host code. Clear
/// every bit before dispatch, ordinary calls and divide faults. A guarded
/// callback can clear the shared mask on its nested call path alone:
/// even a different PC can evict a slot or rebind arbitrary code. Interrupts
/// change the depth limit, which call_primary still checks on every hit. The
/// trampoline runs handlers only after we return, losing all local bits.
pub(super) fn reusable(
    r: &Region,
    sites: &Sites<'_>,
    leaves: &[&Region],
    callee_pop: &dyn Fn(u32) -> Option<i32>,
) -> Vec<u32> {
    let mut looped = false;
    for (i, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                Op::Const(_)
                | Op::Param(_)
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Select(..)
                | Op::Div { .. }
                | Op::Load { .. }
                | Op::Store { .. }
                | Op::LoadState(_)
                | Op::StoreState(S_FCC, _)
                | Op::LoadSlot(_)
                | Op::StoreSlot(..)
                | Op::DivError { .. }
                | Op::Call(_)
                | Op::Br(Target::Out(_))
                | Op::BrIf(_, Target::Out(_)) => {}
                Op::X87(_) if !op.is_helper() => {}
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.poll.is_none() => {
                    looped |= e.to as usize <= i;
                }
                _ => return vec![],
            }
        }
    }
    if !looped {
        return vec![];
    }
    // When a single indirect site owns all private copies, an ordinary
    // integer callback can borrow the mask too. These bodies retain
    // their real depth. Their only possible observers are direct calls
    // through normal shims, which clear the mask before any transfer.
    // The cold resume dispatcher omits these larger copies.
    if sites.len() == 1
        && !r.split
        && vec_mask(r) == 0
        && let Some(bodies) = sites.values().next()
        && bodies.len() == leaves.len()
        && bodies.iter().all(|l| {
            object_callback(l).is_some()
                && l.blocks
                    .iter()
                    .flat_map(|b| &b.ops)
                    .any(|op| matches!(op, Op::BrIf(..)))
                && !leaf::inline_return(l)
                && !leaf::guarded(l, callee_pop)
                && !leaf::guarded_regs(l, leaves, callee_pop)
        })
    {
        return bodies.iter().map(|l| l.pc).collect();
    }
    // A guarded callback can borrow its caller's mask when the
    // private copy has exactly one possible call out. Keep every
    // resume entry on the same signature as the primary path.
    let guards =
        vec_mask(r) == 0 && primary_entry(r, leaves, Addresses::Wrapping, callee_pop).is_none();
    sites
        .values()
        .flatten()
        .filter(|body| {
            leaf::eligible(body)
                || guards
                    && leaf::guarded(body, callee_pop)
                    && leaf::guarded_regs(body, leaves, callee_pop)
                    && !called_by_a_sibling(body, leaves)
        })
        .map(|r| r.pc)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(u32::BITS as usize)
        .collect()
}

/// Whether another private copy calls `body` directly. It has no mask to
/// pass on, so `body` can't take one (issue 2942).
fn called_by_a_sibling(body: &Region, leaves: &[&Region]) -> bool {
    leaves.iter().any(|l| {
        l.pc != body.pc
            && l.blocks.iter().any(|b| {
                matches!(b.ops.last(), Some(Op::Call(c))
                    if constant(b, c.exit.pc) == Some(body.pc))
            })
    })
}

pub(super) struct CallbackLoops {
    pub private: Vec<Option<B>>,
    pub guarded: Vec<bool>,
    pub late: Vec<bool>,
    chained: bool,
}

pub(super) fn callback_loops(
    r: &Region,
    sites: &Sites<'_>,
    leaves: &[&Region],
    forwarded: &[u32],
    callee_pop: &dyn Fn(u32) -> Option<i32>,
) -> CallbackLoops {
    let mut private = vec![None; r.blocks.len()];
    let mut guarded = vec![false; r.blocks.len()];
    let mut late = vec![false; r.blocks.len()];
    let mut chained = false;
    let mut next_call = vec![None; r.blocks.len()];
    for (&bi, bodies) in sites {
        if let Some(Op::Call(c)) = r.blocks[bi].ops.last()
            && let Some(next) = c.cont
            && next as usize > bi
        {
            late[bi] = call_flag_only(&r.blocks[bi].ops, c);
            if late[bi] && bodies.iter().all(|l| forwarded.contains(&l.pc)) {
                next_call[bi] = Some(next as usize);
                // The hot path through a guarded helper can return
                // without publishing the register file. It does not
                // require a direct backedge from the continuation.
                guarded[bi] = bodies
                    .iter()
                    .any(|l| leaf::guarded_regs(l, leaves, callee_pop));
            }
        }
    }
    // A loop may make several callbacks before testing its latch.
    // Every link must independently pass the checks above, and the
    // strictly increasing continuations guarantee termination.
    for &start in sites.keys() {
        let Some(mut latch) = next_call[start] else {
            continue;
        };
        while let Some(n) = next_call[latch] {
            latch = n;
        }
        if r.blocks[latch].ops.iter().any(|op| {
            matches!(op, Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                if e.poll.is_none() && e.to as usize == start)
        }) {
            let mut site = start;
            while let Some(n) = next_call[site] {
                chained |= site != start;
                private[site] = Some(latch as B);
                site = n;
            }
        }
    }
    CallbackLoops {
        private,
        guarded,
        late,
        chained,
    }
}

/// Several callbacks in one loop can carry values straight through their
/// returns. Keep arbitrary resume inputs out of the ordinary continuations
/// so the optimizer can sink unused return flags to the exceptional edges.
pub(super) fn callback_entry(
    r: &Region,
    sites: &Sites<'_>,
    leaves: &[&Region],
    callee_pop: &dyn Fn(u32) -> Option<i32>,
) -> Option<usize> {
    if r.split
        || r.blocks.len() > 32
        || r.entries.len() < 2
        || sites.len() < 2
        || vec_mask(r) != 0
        || r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() > 1024
        // A guarded callback can borrow the checked-target mask.
        // Only the primary copy provides that argument, so leave any
        // module needing that shared signature unsplit.
        || !sites.values().flatten().all(|l| {
            vec_mask(l) == 0 && leaf::eligible(l) && !leaf::guarded_regs(l, leaves, callee_pop)
        })
    {
        return None;
    }
    let forwarded = leaf::forwardable(r, leaves, false, callee_pop);
    let entry = r.entries.iter().find(|&&(pc, _)| pc == r.pc)?.1;
    callback_loops(r, sites, leaves, &forwarded, callee_pop)
        .chained
        .then_some(entry as usize)
}

impl Lx<'_> {
    /// An indirect switch has several rare users of the same flag word.
    /// LLVM keeps its construction above the switch. Sink a short suffix
    /// of pure integer operations into each cold block. It must end at
    /// CALL and supply only flags. Loads retain their original SSA values
    /// even when the return address push overwrites the source in memory.
    pub(super) fn flag_suffix<'b>(&self, ops: &'b [Op]) -> Option<(usize, &'b Call)> {
        if self.indirect.is_empty() || self.tail.is_some() {
            return None;
        }
        let Some(Op::Call(c)) = ops.last() else {
            return None;
        };
        let end = ops.len() - 1;
        let flags = c.exit.state[P_FLAGS as usize] as usize;
        if flags + 1 != end
            || !matches!(ops[flags], Op::Bin(Bin::Or, ..))
            || constant(&self.r.blocks[self.bi], c.exit.pc).is_some()
        {
            return None;
        }
        let mut first = end;
        let saved = c
            .exit
            .state
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != P_FLAGS as usize)
            .map(|(_, &v)| v)
            .fold(c.exit.pc, u32::max) as usize;
        // A full CMP flag expression takes roughly 33 ops including constants.
        use Bin::*;
        while first > (saved + 1).max(end.saturating_sub(36))
            && matches!(
                ops[first - 1],
                Op::Const(_)
                    | Op::Param(_)
                    | Op::Eqz(_)
                    | Op::Popcnt(_)
                    | Op::Bin(And | Or | Xor | Shl | ShrU | ShrS | Eq | Ne | LtU, ..)
            )
        {
            first -= 1;
        }
        (first < end).then_some((first, c))
    }

    pub(super) fn delayed_indirect(&self) -> bool {
        self.late_call_flags.get(self.bi) == Some(&true)
            && !self.indirect.is_empty()
            && self.late.contains_key(&self.bi)
    }

    pub(super) fn restore_call_flags(&mut self, flags: V) {
        if let Some(first) = self.copy_flags {
            self.ops(first as usize..flags as usize + 1);
        }
        // A loop backedge is emitted after this block. Record each
        // cold use so it can receive its own flag expression once that
        // edge is known. Sharing one expression hoists it above the switch.
        let direct = self.private_regs
            && self.late_call_flags.get(self.bi) == Some(&true)
            && self.late.contains_key(&self.bi);
        let indirect = (self.private_regs || self.delayed_indirect())
            && !self.indirect.is_empty()
            && self.vmask == 0;
        if (direct || indirect)
            && matches!(
                self.r.blocks[self.bi].ops[flags as usize],
                Op::Param(P_FLAGS)
            )
        {
            let value = format!("%b{}_cold{}_p{P_FLAGS}", self.bi, self.cold_flags.len());
            self.cold_flags.push(self.body.len());
            self.store_state(S_FLAGS, &value);
        } else {
            self.store_state(S_FLAGS, &self.val(flags));
        }
    }

    pub(super) fn invalidate_indirect(&mut self) {
        if self.borrowed_check || !self.reusable.is_empty() {
            self.body += "  store i32 0, ptr %checked, align 4\n";
        }
    }

    // A dispatch miss can observe and change the complete Context. Move
    // all private guest state to the CPU before it and reload on return.
    pub(super) fn dispatch_state(&mut self, into: bool) {
        self.private_regs = !into;
        let args: Vec<_> = (0..NP as u32)
            .map(|k| self.load_state(param_off(k)))
            .collect();
        self.private_regs = into;
        self.flush_regs(&args);
    }

    // Give LLVM a direct path from a private callback's stores to the
    // first use of its result. A join with arbitrary dispatch and resume
    // state hides the addresses and keeps redundant guest loads alive.
    fn callback_latch(&mut self, c: &Call, name: &str, join: &str, suffix: &'static str) -> bool {
        let caller = self.bi;
        let latch = caller + 1;
        // The exchange preheader defines the serial guard once for the
        // whole loop. Duplicating that block gives the guard several
        // definitions, none of which dominates the loop.
        if !self.private_regs
            || self.exchange.is_some_and(|p| p.preheader == latch)
            || self.r.split
            || self.div_merges.contains(&caller)
            || self.index_alias.is_some()
            || self.vmask != 0
            || c.cont != Some(latch as B)
            || self.private_callbacks.get(caller) != Some(&c.cont)
            || self.callback_body
            || self.values.is_some()
            || !self.fast.is_empty()
            || self.fast_suffix.is_some()
            || self.copy_flags.is_some()
            || self.linear_bases != 0
            || self.self_loop.is_some()
            || self.tail.is_some()
        {
            return false;
        }
        let ops = &self.r.blocks[latch].ops;
        let [
            body @ ..,
            Op::BrIf(test, Target::Block(back)),
            Op::Br(Target::Block(exit)),
        ] = ops.as_slice()
        else {
            return false;
        };
        // One scalar result read, with no helper, poll, write or other
        // side exit. Keep every guest access on the original path.
        if body.len() > 64
            || back.to as usize != caller
            || (exit.to as usize) <= latch
            || back.poll.is_some()
            || exit.poll.is_some()
        {
            return false;
        }
        let mut load = false;
        for op in body {
            match op {
                Op::Param(_) | Op::Const(_) | Op::Eqz(_) | Op::Popcnt(_) => {}
                Op::Bin(
                    Bin::Add
                    | Bin::Sub
                    | Bin::And
                    | Bin::Or
                    | Bin::Xor
                    | Bin::Shl
                    | Bin::ShrU
                    | Bin::Eq
                    | Bin::Ne
                    | Bin::LtU,
                    ..,
                ) => {}
                Op::Load { addr, .. }
                    if !load && matches!(ranges::displacement(ops, *addr), Some((0, _))) =>
                {
                    load = true
                }
                _ => return false,
            }
        }
        if !load {
            return false;
        }
        // The join still handles redirects and depth denial. Branch only
        // after the ordinary return check and read the actual result frame.
        let enter = self.fresh("callback_latch");
        let again = self.fresh("callback_back");
        let leave = self.fresh("callback_exit");
        let _ = writeln!(
            self.body,
            "  {name}next_pc = icmp eq i32 {name}r, {}\n  br i1 {name}next_pc, label %{enter}, label %{join}, !prof !5",
            c.exit.next as i32
        );
        self.label(enter);
        for k in 0..NP as u32 {
            let value = self.load_state(param_off(k));
            let _ = writeln!(self.body, "  %b{latch}_p{k}{suffix} = add i32 {value}, 0");
        }
        self.bi = latch;
        self.fast = 0..ops.len();
        self.fast_suffix = Some(suffix);
        self.ops(0..body.len());
        let _ = writeln!(
            self.body,
            "  {name}again = icmp ne i32 {}, 0\n  br i1 {name}again, label %{again}, label %{leave}",
            self.val(*test)
        );
        self.label(again);
        let args = back.args.map(|v| self.val(v)).to_vec();
        self.delay_flags(back, &args);
        self.edge(back.to, args);
        self.label(leave);
        self.edge(exit.to, exit.args.map(|v| self.val(v)).to_vec());
        self.fast = 0..0;
        self.fast_suffix = None;
        self.bi = caller;
        true
    }

    pub(super) fn call_indirect(&mut self, me: &str, target: &str, bodies: &[&Region], c: &Call) {
        let flags = c.exit.state[P_FLAGS as usize];
        let slow = self.fresh("dispatch");
        let join = self.fresh("returned");
        let _ = writeln!(self.body, "  switch i32 {target}, label %{slow} [");
        for body in bodies {
            let pc = body.pc;
            let _ = writeln!(self.body, "    i32 {pc}, label %{slow}_{pc:x}");
        }
        self.body += "  ]\n";
        let mut incoming = vec![format!("[ {me}dispatch, %{slow} ]")];
        let short = bodies.len() <= 2
            && bodies
                .iter()
                .all(|b| b.pc != c.exit.next && leaf::eligible(b));
        for (i, body) in bodies.iter().enumerate() {
            let pc = body.pc;
            self.label(format!("{slow}_{pc:x}"));
            let hit = self.fresh("hit");
            let name = format!("{me}fn{pc:x}");
            let warm = self
                .reusable
                .iter()
                .position(|&t| t == pc)
                .map(|i| 1u32 << i);
            let confirmed = if let Some(bit) = warm {
                let check = self.fresh("check");
                let _ = writeln!(
                    self.body,
                    "  {name}mask = load i32, ptr %checked, align 4
  {name}bit = and i32 {name}mask, {bit}
  {name}warm = icmp ne i32 {name}bit, 0
  br i1 {name}warm, label %{hit}, label %{check}, !prof !5"
                );
                self.label(check);
                self.fresh("confirmed")
            } else {
                hit.clone()
            };
            let _ = writeln!(
                self.body,
                "  {name}cached = call i32 @tcic_{pc:x}(ptr %st)
  {name}hit = icmp ne i32 {name}cached, 0
  br i1 {name}hit, label %{confirmed}, label %{slow}, !prof !5"
            );
            if let Some(bit) = warm {
                self.label(confirmed);
                let _ = writeln!(
                    self.body,
                    "  {name}next = or i32 {name}mask, {bit}
  store i32 {name}next, ptr %checked, align 4
  br label %{hit}"
                );
            }
            self.label(hit);
            // A nested call can rebind functions or evict a slot. A
            // guarded body with a reusable bit invalidates the whole
            // mask itself before it executes its nested call.
            let leaf = leaf::eligible(body);
            if !leaf && warm.is_none() {
                self.invalidate_indirect();
            }
            let expected = self.dead_return(c, pc);
            let guarded = leaf::guarded(body, &|t| self.ret_pop(t));
            self.call_primary(&name, pc, c, leaf || guarded, expected, 0);
            incoming.push(format!("[ {name}r, %{} ]", self.cur));
            let suffix = if i == 0 { "cb0" } else { "cb1" };
            if !short || !self.callback_latch(c, &name, &join, suffix) {
                let _ = writeln!(self.body, "  br label %{join}");
            }
        }
        self.label(slow);
        self.invalidate_indirect();
        // The probe reads only the cache. An unknown target may enter
        // with live flags and must see the caller's complete state.
        if self.copy_flags.is_some() || self.private_regs || self.delayed_indirect() {
            self.restore_call_flags(flags);
        }
        let private = self.private_regs;
        if private {
            self.dispatch_state(false);
        }
        self.fn_rec.hand_str(target);
        let _ = writeln!(
            self.body,
            "  {me}dispatch = call i32 @tcir_dispatch(ptr %st, i32 {target})"
        );
        if private {
            self.dispatch_state(true);
        }
        let _ = writeln!(self.body, "  br label %{join}");
        self.label(join);
        let _ = writeln!(self.body, "  {me}r = phi i32 {}", incoming.join(", "));
    }
}
