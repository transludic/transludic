//! Guest addresses are computed modulo 2^32. Share the host pointer only
//! where the guest additions are proved not to cross zero.
use super::*;
use std::collections::{BTreeMap, HashSet};

/// Peel constant displacements in the same wrapping arithmetic as the guest.
/// Handles constants on either side of `Add` and on the right of `Sub`.
pub(super) fn base_offset(ops: &[Op], mut v: V) -> (V, i32) {
    let mut offset = 0i32;
    loop {
        match ops[v as usize] {
            Op::Bin(Bin::Add, a, b) => {
                if let Op::Const(n) = ops[b as usize] {
                    offset = offset.wrapping_add(n as i32);
                    v = a;
                } else if let Op::Const(n) = ops[a as usize] {
                    offset = offset.wrapping_add(n as i32);
                    v = b;
                } else {
                    break;
                }
            }
            Op::Bin(Bin::Sub, a, b) => {
                if let Op::Const(n) = ops[b as usize] {
                    offset = offset.wrapping_sub(n as i32);
                    v = a;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    (v, offset)
}

/// A block parameter and an i32 displacement. Ignore dynamic indices
/// and non-affine terms.
pub(super) fn displacement(ops: &[Op], v: V) -> Option<(u32, i32)> {
    let (base, offset) = base_offset(ops, v);
    let Op::Param(k) = ops[base as usize] else {
        return None;
    };
    Some((k, offset))
}

/// The largest constant, of either sign, that Addresses::Flat adds outside
/// the 32-bit sum. The runtime reserves NATIVE_GUARD bytes on both sides of
/// the guest's 4 GiB; 64 of them are for the widest access.
pub(super) const FLAT_MAX: i32 = (64 << 10) - 64;
const _: () = assert!(FLAT_MAX as usize + 64 <= runtime::NATIVE_GUARD);

/// Addresses::Checked: the wrapping and the flat index of one access.
/// Kept `noinline` so the check does not leak range assumptions into LLVM
/// optimizations that are absent under `Addresses::Flat`.
const ADDR_SAME: &str =
    "define internal void @tcir_addr_same(i64 %wrapping, i64 %flat) noinline {
  %same = icmp eq i64 %wrapping, %flat
  br i1 %same, label %ok, label %differ
differ:
  call void @llvm.trap()
  unreachable
ok:
  ret void
}";

/// What a guest address widens modulo 2^32:
/// `(base + (index << shift) + disp) mod 2^32`, where `shift` is in 0..=3 (scales 1, 2, 4, 8).
/// Canonicalized so:
/// - `base: None, index: None`: pure constant `disp`.
/// - `base: Some(b), index: None`: single value `b` (never `base: None, index: Some((b, 0))`).
/// - `base: None, index: Some((x, s))`: scaled index alone (`s` in 1..=3).
/// - `base: Some(b), index: Some((x, 0))`: `b <= x` (commutative unscaled sum).
/// - `base: Some(b), index: Some((x, s))`: base + scaled index (`s` in 1..=3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Root {
    pub base: Option<V>,
    pub index: Option<(V, u32)>,
}

impl Root {
    pub(super) fn is_const(self) -> bool {
        self.base.is_none() && self.index.is_none()
    }
}

/// Recognize a scaled term `(x + inner_c) * (1 << s)` modulo 2^32, with `s` in 1..=3.
fn scaled_term(ops: &[Op], v: V) -> Option<((V, u32), i32)> {
    let (v, outer_c) = base_offset(ops, v);
    let (raw_x, shift) = match ops[v as usize] {
        Op::Bin(Bin::Shl, x, n) => match ops[n as usize] {
            Op::Const(s @ 1..=3) => (x, s),
            _ => return None,
        },
        Op::Bin(Bin::Mul, a, b) => match (&ops[a as usize], &ops[b as usize]) {
            (_, Op::Const(2)) => (a, 1),
            (_, Op::Const(4)) => (a, 2),
            (_, Op::Const(8)) => (a, 3),
            (Op::Const(2), _) => (b, 1),
            (Op::Const(4), _) => (b, 2),
            (Op::Const(8), _) => (b, 3),
            _ => return None,
        },
        Op::Bin(Bin::Add, a, b) if a == b => (a, 1),
        _ => return None,
    };
    let (x, inner_c) = base_offset(ops, raw_x);
    if matches!(ops[x as usize], Op::Const(_)) {
        return None;
    }
    let disp = outer_c.wrapping_add(inner_c.wrapping_shl(shift));
    Some(((x, shift), disp))
}

/// A guest address as a canonical root and a constant displacement, modulo 2^32.
/// Normalizes constants on either side of `Add`, constant subtractions, index alone,
/// scales 1/2/4/8, and constants under either operand of the outermost sum.
pub(super) fn root_offset(ops: &[Op], addr: V) -> (Root, i32) {
    let (v, c) = base_offset(ops, addr);
    if let Op::Const(n) = ops[v as usize] {
        return (
            Root {
                base: None,
                index: None,
            },
            c.wrapping_add(n as i32),
        );
    }
    if let Some((index, sc)) = scaled_term(ops, v) {
        return (
            Root {
                base: None,
                index: Some(index),
            },
            c.wrapping_add(sc),
        );
    }
    let Op::Bin(Bin::Add, l, r) = ops[v as usize] else {
        return (
            Root {
                base: Some(v),
                index: None,
            },
            c,
        );
    };
    let ((l, cl), (r, cr)) = (base_offset(ops, l), base_offset(ops, r));
    let c = c.wrapping_add(cl).wrapping_add(cr);
    if let Op::Const(n) = ops[l as usize] {
        let (root, rc) = root_offset(ops, r);
        return (root, c.wrapping_add(n as i32).wrapping_add(rc));
    }
    if let Op::Const(n) = ops[r as usize] {
        let (root, lc) = root_offset(ops, l);
        return (root, c.wrapping_add(n as i32).wrapping_add(lc));
    }
    match (scaled_term(ops, l), scaled_term(ops, r)) {
        (Some((index, sc)), None) => (
            Root {
                base: Some(r),
                index: Some(index),
            },
            c.wrapping_add(sc),
        ),
        (None, Some((index, sc))) => (
            Root {
                base: Some(l),
                index: Some(index),
            },
            c.wrapping_add(sc),
        ),
        (Some(_), Some((index, sc))) => (
            Root {
                base: Some(l),
                index: Some(index),
            },
            c.wrapping_add(sc),
        ),
        (None, None) => {
            if l == r {
                (
                    Root {
                        base: None,
                        index: Some((l, 1)),
                    },
                    c,
                )
            } else {
                let (lo, hi) = if l <= r { (l, r) } else { (r, l) };
                (
                    Root {
                        base: Some(lo),
                        index: Some((hi, 0)),
                    },
                    c,
                )
            }
        }
    }
}

/// Sound inclusive unsigned `[lo, hi]` range of a block-local 32-bit SSA value,
/// derived from constants, unsigned narrow loads, masks, right shifts, and non-wrapping ops.
pub(super) fn local_u32_range(ops: &[Op], v: V) -> (u32, u32) {
    fn go(ops: &[Op], v: V, depth: u32) -> (u32, u32) {
        if depth == 0 {
            return (0, u32::MAX);
        }
        let d = depth - 1;
        match ops[v as usize] {
            Op::Const(c) => (c, c),
            Op::Load {
                size: 1,
                signed: false,
                ..
            } => (0, 0xff),
            Op::Load {
                size: 2,
                signed: false,
                ..
            } => (0, 0xffff),
            Op::Eqz(_)
            | Op::Bin(
                Bin::Eq
                | Bin::Ne
                | Bin::LtU
                | Bin::LtS
                | Bin::LeU
                | Bin::LeS
                | Bin::GtU
                | Bin::GtS
                | Bin::GeU
                | Bin::GeS
                | Bin::FEq
                | Bin::FLt
                | Bin::FLe
                | Bin::FUno,
                ..,
            ) => (0, 1),
            Op::Popcnt(_) => (0, 32),
            Op::Bin(Bin::And, a, b) => {
                let (_, ha) = go(ops, a, d);
                let (_, hb) = go(ops, b, d);
                (0, ha.min(hb))
            }
            Op::Bin(Bin::ShrU, a, b) => {
                if let Op::Const(k @ 0..=31) = ops[b as usize] {
                    let (la, ha) = go(ops, a, d);
                    (la >> k, ha >> k)
                } else {
                    (0, u32::MAX)
                }
            }
            Op::Bin(Bin::Or, a, b) => {
                let (la, ha) = go(ops, a, d);
                let (lb, hb) = go(ops, b, d);
                let m = ha | hb;
                let hi = if m == 0 {
                    0
                } else {
                    u32::MAX >> m.leading_zeros()
                };
                (la.max(lb), hi)
            }
            Op::Bin(Bin::Add, a, b) => {
                let (la, ha) = go(ops, a, d);
                let (lb, hb) = go(ops, b, d);
                if u64::from(ha) + u64::from(hb) <= u64::from(u32::MAX) {
                    (la + lb, ha + hb)
                } else {
                    (0, u32::MAX)
                }
            }
            Op::Bin(Bin::Sub, a, b) => {
                let (la, ha) = go(ops, a, d);
                let (lb, hb) = go(ops, b, d);
                if la >= hb {
                    (la - hb, ha - lb)
                } else {
                    (0, u32::MAX)
                }
            }
            Op::Bin(Bin::Shl, a, b) => {
                if let Op::Const(k @ 0..=31) = ops[b as usize] {
                    let (la, ha) = go(ops, a, d);
                    if (u64::from(ha) << k) <= u64::from(u32::MAX) {
                        (la << k, ha << k)
                    } else {
                        (0, u32::MAX)
                    }
                } else {
                    (0, u32::MAX)
                }
            }
            Op::Select(_, a, b) => {
                let (la, ha) = go(ops, a, d);
                let (lb, hb) = go(ops, b, d);
                (la.min(lb), ha.max(hb))
            }
            _ => (0, u32::MAX),
        }
    }
    go(ops, v, 12)
}

/// Whether `((x << shift) + (disp as u32))` is proved not to exceed `u32::MAX`
/// using block-local unsigned bounds on `x`.
fn bounded_const_index(ops: &[Op], x: V, shift: u32, disp: i32) -> bool {
    let (_, hi) = local_u32_range(ops, x);
    let scaled_hi = u64::from(hi) << shift;
    let disp_u = u64::from(disp as u32);
    disp_u.checked_add(scaled_hi).is_some_and(|m| m <= u64::from(u32::MAX))
}

/// Region-wide zero-extended representative plan for address-used GPRs and SSA defs.
pub(super) struct ZextPlan {
    /// Per-block bitmask of GPR params (0..8) that get a `phi i64` representative `%b{bi}_p{k}z`.
    pub phis: Vec<u8>,
    /// Per-block set of SSA op indices `v` that emit `{me}z = zext i32 {me} to i64` at def.
    pub defs: Vec<HashSet<V>>,
    /// Bitmask of entry GPRs (0..8) that need `%ez{k} = zext i32 ... to i64` in `entry:`.
    pub entry_mask: u8,
}

impl ZextPlan {
    pub(super) fn empty(blocks: usize) -> Self {
        Self {
            phis: vec![0; blocks],
            defs: vec![HashSet::new(); blocks],
            entry_mask: 0,
        }
    }

    pub(super) fn def_eligible(op: &Op) -> bool {
        matches!(
            op,
            Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Select(..)
                | Op::Load { .. }
                | Op::Load64(_)
                | Op::Load128(_)
                | Op::LoadState(_)
                | Op::LoadSlot(_)
                | Op::Div { .. }
                | Op::PackedLane { .. }
        )
    }

    /// Analyze address operands across `r` to decide which block parameters get `phi i64`
    /// representatives and which block-local 32-bit defs get `zext i32 -> i64` at definition.
    pub(super) fn analyze(
        r: &Region,
        addresses: Addresses,
        enable_phis: bool,
        entry_blocks: impl IntoIterator<Item = usize>,
        need_entry_esp: bool,
    ) -> Self {
        let n = r.blocks.len();
        let mut phis = vec![0u8; n];
        let mut defs = vec![HashSet::new(); n];
        let mut record_use = |bi: usize, ops: &[Op], v: V| match ops[v as usize] {
            Op::Param(k) if k < 8 => {
                if enable_phis && !reduce::register_spin(ops) {
                    phis[bi] |= 1 << k;
                }
            }
            ref op if Self::def_eligible(op) => {
                defs[bi].insert(v);
            }
            _ => {}
        };
        for (bi, b) in r.blocks.iter().enumerate() {
            let ops = &b.ops;
            for op in ops {
                let access = match *op {
                    Op::Load { addr, .. }
                    | Op::Store { addr, .. }
                    | Op::Load64(addr)
                    | Op::Store64(addr, _)
                    | Op::Load128(addr)
                    | Op::Store128(addr, _)
                    | Op::X87(
                        X87::LoadF64(addr)
                        | X87::StoreF64(addr)
                        | X87::Arith(_, _, FSrc::Mem64(addr))
                        | X87::Com(FSrc::Mem64(addr)),
                    ) => Some((addr, 0i32)),
                    Op::Call(ref c) => Some((c.exit.state[P_ESP as usize], -4i32)),
                    _ => None,
                };
                let Some((addr, below)) = access else {
                    continue;
                };
                let (root, c) = root_offset(ops, addr);
                let c = c.wrapping_add(below);
                if root.is_const() {
                    continue;
                }
                if addresses == Addresses::Wrapping {
                    if below == 0 {
                        record_use(bi, ops, addr);
                    }
                    continue;
                }
                match (root.base, root.index) {
                    (Some(base), None) => {
                        if c == 0
                            || (-FLAT_MAX..=FLAT_MAX).contains(&c)
                            || bounded_const_index(ops, base, 0, c)
                        {
                            record_use(bi, ops, base);
                        } else if below == 0 {
                            record_use(bi, ops, addr);
                        }
                    }
                    (None, Some((x, shift))) => {
                        if bounded_const_index(ops, x, shift, c) {
                            record_use(bi, ops, x);
                        } else if below == 0 && c != 0 && !(-FLAT_MAX..=FLAT_MAX).contains(&c) {
                            record_use(bi, ops, addr);
                        }
                    }
                    (Some(_), Some(_)) => {
                        if below == 0 && c != 0 && !(-FLAT_MAX..=FLAT_MAX).contains(&c) {
                            record_use(bi, ops, addr);
                        }
                    }
                    (None, None) => {}
                }
            }
        }
        if enable_phis {
            // Identify blocks that participate in any loop (have a backedge or lie between
            // a loop header and its latch).
            let mut in_loop = vec![false; n];
            for (bi, b) in r.blocks.iter().enumerate() {
                for op in &b.ops {
                    if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op {
                        let to = e.to as usize;
                        if to <= bi {
                            for slot in &mut in_loop[to..=bi] {
                                *slot = true;
                            }
                        }
                    }
                }
            }
            let mut changed = true;
            while changed {
                changed = false;
                for (bi, b) in r.blocks.iter().enumerate() {
                    let ops = &b.ops;
                    let can_phi = !reduce::register_spin(ops);
                    for op in ops {
                        let (Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))) = op else {
                            continue;
                        };
                        let to = e.to as usize;
                        let mask = phis[to];
                        if mask == 0 {
                            continue;
                        }
                        for k in 0..8usize {
                            if mask & (1 << k) == 0 {
                                continue;
                            }
                            let arg = e.args[k];
                            match ops[arg as usize] {
                                Op::Param(src) if src < 8 && can_phi && (in_loop[bi] || bi >= to) => {
                                    let bit = 1u8 << src;
                                    if phis[bi] & bit == 0 {
                                        phis[bi] |= bit;
                                        changed = true;
                                    }
                                }
                                ref o if Self::def_eligible(o) => {
                                    defs[bi].insert(arg);
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        let mut entry_mask = if need_entry_esp { 1u8 << P_ESP } else { 0 };
        for bi in entry_blocks {
            if let Some(&m) = phis.get(bi) {
                entry_mask |= m;
            }
        }
        Self {
            phis,
            defs,
            entry_mask,
        }
    }
}

/// Per-block interning cache for normalized guest address computations.
/// Entries are only read/written on the block's dominating spine (`can_cache()`).
#[derive(Default)]
pub(super) struct AddrCache {
    /// i32 SSA name -> zero-extended i64 SSA name.
    pub zexts: HashMap<String, String>,
    /// (x, shift) -> 32-bit `shl i32` SSA name.
    scaled_i32: HashMap<(V, u32), String>,
    /// Root -> 32-bit root SSA name.
    roots_i32: HashMap<Root, String>,
    /// (zext_i64_name, shift) -> 64-bit `shl i64` SSA name.
    scaled_i64: HashMap<(String, u32), String>,
    /// (mem_base, offset_i64) -> `getelementptr i8, ptr mem_base, i64 offset_i64`.
    base_ptrs: HashMap<(String, String), String>,
    /// (base_ptr, disp_i64) -> `getelementptr i8, ptr base_ptr, i64 disp_i64`.
    final_ptrs: HashMap<(String, i64), String>,
    /// Roots that have at least one non-zero flat displacement in this block.
    flat_roots: HashSet<Root>,
    /// Monotonic id for interned SSA names in this block.
    next_id: u32,
}

impl AddrCache {
    pub(super) fn seed_block(
        &mut self,
        bi: usize,
        ops: &[Op],
        addresses: Addresses,
        apart: &Apart,
        phi_mask: u8,
        entry_esp_zext: bool,
    ) {
        for k in 0..8u32 {
            if phi_mask & (1 << k) != 0 {
                self.zexts
                    .insert(format!("%b{bi}_p{k}"), format!("%b{bi}_p{k}z"));
            }
        }
        if entry_esp_zext {
            self.zexts.insert("%esp".into(), format!("%ez{P_ESP}"));
        }
        if addresses == Addresses::Wrapping {
            return;
        }
        for op in ops {
            let access = match *op {
                Op::Load { addr, .. }
                | Op::Store { addr, .. }
                | Op::Load64(addr)
                | Op::Store64(addr, _)
                | Op::Load128(addr)
                | Op::Store128(addr, _)
                | Op::X87(
                    X87::LoadF64(addr)
                    | X87::StoreF64(addr)
                    | X87::Arith(_, _, FSrc::Mem64(addr))
                    | X87::Com(FSrc::Mem64(addr)),
                ) => Some((addr, 0i32)),
                Op::Call(ref c) => Some((c.exit.state[P_ESP as usize], -4i32)),
                _ => None,
            };
            let Some((addr, below)) = access else {
                continue;
            };
            let (root, c) = root_offset(ops, addr);
            let c = c.wrapping_add(below);
            if !root.is_const()
                && c != 0
                && (-FLAT_MAX..=FLAT_MAX).contains(&c)
                && !apart.contains(&(root, c))
            {
                self.flat_roots.insert(root);
            }
        }
    }
}

/// A block's addresses that keep the wrapping form (neighbours_apart).
pub(super) type Apart = HashSet<(Root, i32)>;

/// The register values an op hands on: to the state struct (an exit, a
/// call, a fallback) or to another block's parameters.
fn states(op: &Op) -> Vec<&[V; NP]> {
    fn target(t: &Target) -> Vec<&[V; NP]> {
        match t {
            Target::Block(e) => {
                let mut v = vec![&e.args];
                v.extend(e.poll.as_deref().map(|x| &x.state));
                v
            }
            Target::Out(x) => vec![&x.state],
        }
    }
    match op {
        Op::Fallback { state, .. } | Op::Ext { state, .. } => vec![state],
        Op::BrIf(_, t) | Op::Br(t) => target(t),
        Op::Call(c) => vec![&c.exit.state],
        _ => Vec::new(),
    }
}

/// The register struct and the guest stack hold the same pairs of words:
/// `push esi; push edi` stores two neighbouring registers to neighbouring
/// guest words, `pop edi; pop esi` (or arguments read back before a call)
/// loads them again. Each is two 4-byte loads feeding two 4-byte stores,
/// one side in the struct and one in guest memory. Where LLVM can prove
/// both sides adjacent, its SLP vectorizer makes them one 8-byte load and
/// one 8-byte store. The words it loads were written as two 4-byte stores
/// a moment before (the pushes of the prologue or of the caller; the
/// caller's stores to the struct before the call), so the wide load can't
/// be forwarded from the store buffer and waits for both to retire: about
/// a dozen cycles at every call or return. The struct's fields are always
/// adjacent; the flat form is what lets LLVM see the guest words as
/// adjacent too. So one address of each such pair keeps the wrapping form
/// (for every access of the block to it: a store and a load of one word
/// stay one expression):
///  - two registers that are neighbours in the struct, handed on by the
///    block as unchanged 4-byte loads of neighbouring words;
///  - the incoming values of two such registers stored to neighbouring
///    words.
/// Only a choice of form; either is right for any address.
pub(super) fn neighbours_apart(b: &Block) -> Apart {
    type At = (Root, i32);
    let pair = |(r0, c0): At, (r1, c1): At| {
        (!r0.is_const() && r0 == r1 && c0.wrapping_sub(c1).unsigned_abs() == 4)
            .then(|| (r0, c0.min(c1), c0.max(c1)))
    };
    let mut pairs = Vec::new();
    let word = |v: V| match b.ops[v as usize] {
        Op::Load { size: 4, addr, .. } => Some(root_offset(&b.ops, addr)),
        _ => None,
    };
    for state in b.ops.iter().flat_map(states) {
        // The eight registers; the flags word after them is no reload.
        for w in state[..8].windows(2) {
            if let (Some(at0), Some(at1)) = (word(w[0]), word(w[1])) {
                pairs.extend(pair(at0, at1));
            }
        }
    }
    let pushed: Vec<(u32, At)> = b
        .ops
        .iter()
        .filter_map(|op| match *op {
            Op::Store { size: 4, addr, val } => match b.ops[val as usize] {
                Op::Param(k) if k < 8 => Some((k, root_offset(&b.ops, addr))),
                _ => None,
            },
            _ => None,
        })
        .collect();
    for (i, &(k0, at0)) in pushed.iter().enumerate() {
        for &(k1, at1) in &pushed[i + 1..] {
            if k0.abs_diff(k1) == 1 {
                pairs.extend(pair(at0, at1));
            }
        }
    }
    // A run of neighbours (three pops) needs only every second one.
    pairs.sort_unstable_by_key(|&(_, lo, _)| lo);
    let mut apart = Apart::new();
    for (root, lo, hi) in pairs {
        if !apart.contains(&(root, lo)) {
            apart.insert((root, hi));
        }
    }
    apart
}

/// A loop follows a link and retains the successor in a field or
/// a register. Predict that value to shorten the next dependent load
/// chain. Arbitrary dispatch entries and aliasing stores require both
/// the original guest load and the exact equality check.
#[derive(Clone, Copy)]
pub(super) struct Link {
    pub load: usize,
    source: Prediction,
}

#[derive(Clone, Copy)]
enum Prediction {
    Store(usize),
    Register(usize),
}

impl Link {
    pub(super) fn store(self) -> Option<usize> {
        match self.source {
            Prediction::Store(i) => Some(i),
            Prediction::Register(_) => None,
        }
    }
}

pub(super) fn link(r: &Region, bi: usize) -> Option<Link> {
    let ops = &r.blocks[bi].ops;
    if ops.len() > 128 {
        return None;
    }
    let mut access = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| matches!(op, Op::Load { .. } | Op::Store { .. }));
    let (load, Op::Load { addr, size: 4, .. }) = access.next()? else {
        return None;
    };
    let field = displacement(ops, *addr)?;
    let (next, Op::Load { addr, size: 4, .. }) = access.next()? else {
        return None;
    };
    let (base, offset) = base_offset(ops, *addr);
    if base as usize != load {
        return None;
    }
    // A traversal can read the next link to test for the end, then
    // carry both that address and its contents around the loop.
    // Predict from the saved register if they reach this load again.
    // The comparison still catches incoming dispatch, a changed
    // pointer and writes through aliases between the two loads.
    let reg = field.0 as usize;
    for op in ops {
        if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op
            && (bi.saturating_sub(1)..=bi).contains(&(e.to as usize))
            && base_offset(ops, e.args[reg]) == (base, offset.wrapping_sub(field.1))
            && let Some(k) = e.args[..P_FLAGS as usize]
                .iter()
                .position(|&v| v as usize == next)
        {
            let middle = &r.blocks[e.to as usize];
            if e.to as usize == bi || middle.ops.iter().any(|op| {
                matches!(op, Op::Br(Target::Block(out)) | Op::BrIf(_, Target::Block(out))
                    if out.to as usize == bi && changed_args(middle, &out.args) & ((1 << reg) | (1 << k)) == 0)
            }) {
                return Some(Link { load, source: Prediction::Register(k) });
            }
        }
    }
    let (store, _) = access.find(|&(_, op)| {
        matches!(op, Op::Store { addr, size: 4, val }
            if displacement(ops, *addr) == Some(field) && *val as usize == next)
    })?;
    // Profitability only. A nearby backedge with the same base is
    // likely to reload this pointer. Dispatch can still enter anywhere.
    for (i, b) in r.blocks.iter().enumerate().skip(bi).take(4) {
        for op in &b.ops {
            if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op
                && (i.saturating_sub(3)..=bi).contains(&(e.to as usize))
                && matches!(b.ops[e.args[field.0 as usize] as usize], Op::Param(n) if n == field.0)
            {
                return Some(Link {
                    load,
                    source: Prediction::Store(store),
                });
            }
        }
    }
    None
}

impl Lx<'_> {
    pub(super) fn predict_link(&mut self, me: &str, link: Link) {
        let miss = self.fresh("changed");
        let ready = self.fresh("linked");
        let from = self.cur.clone();
        let guess = match link.source {
            Prediction::Register(k) => format!("%b{}_p{k}", self.bi),
            Prediction::Store(_) => {
                let _ = writeln!(
                    self.body,
                    "  {me}guess = load i32, ptr %b{}_link, align 4",
                    self.bi
                );
                format!("{me}guess")
            }
        };
        let _ = writeln!(
            self.body,
            "  {me}hit = icmp eq i32 {me}l, {guess}
  br i1 {me}hit, label %{ready}, label %{miss}, !prof !5"
        );
        self.label(miss.clone());
        let _ = writeln!(self.body, "  br label %{ready}");
        self.label(ready);
        let _ = writeln!(
            self.body,
            "  {me} = phi i32 [ {guess}, %{from} ], [ {me}l, %{miss} ]"
        );
    }
}

/// Return the one edge worth fully unrolling in a single-entry copy.
pub(super) fn lookup_loop(r: &Region, entry: usize) -> Option<(B, B)> {
    byte_lookup_loop(r, entry)
        .map(|i| (i, i))
        .or_else(|| indexed_loop(r, entry))
}

/// A branchy loop over a small, fixed set of dword addresses. Arbitrary
/// resume entries obscure the initial index and introduce side entries
/// into the loop. In the primary copy LLVM can fold each address into
/// its memory operand. No memory is assumed disjoint or reordered here.
fn indexed_loop(r: &Region, entry: usize) -> Option<(B, B)> {
    let edges = || {
        r.blocks.iter().enumerate().flat_map(|(i, b)| {
            b.ops.iter().filter_map(move |op| match op {
                Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => Some((i, e)),
                _ => None,
            })
        })
    };
    for (latch, block) in r.blocks.iter().enumerate() {
        for op in &block.ops {
            let Op::BrIf(c, Target::Block(back)) = op else {
                continue;
            };
            let head = back.to as usize;
            if head >= latch || (head..=latch).contains(&entry) || back.poll.is_some() {
                continue;
            }
            let Op::Bin(cmp @ (Bin::GtS | Bin::LtS | Bin::Ne), next, limit) =
                block.ops[*c as usize]
            else {
                continue;
            };
            let (Some((reg, step)), Op::Const(end)) =
                (displacement(&block.ops, next), &block.ops[limit as usize])
            else {
                continue;
            };
            let k = reg as usize;
            if back.args[k] != next || step == 0 || step % 4 != 0 {
                continue;
            }
            // Require a single initial value and an unchanged index on
            // every internal edge except for the increment on the latch.
            let mut start = None;
            if !edges().all(|(i, edge)| {
                let to = edge.to as usize;
                if !(head..=latch).contains(&to) || std::ptr::eq(edge, back) {
                    return true;
                }
                let ops = &r.blocks[i].ops;
                let arg = edge.args[k];
                if (head..=latch).contains(&i) {
                    return i < to && matches!(ops[arg as usize], Op::Param(p) if p == reg);
                }
                to == head
                    && matches!(ops[arg as usize], Op::Const(n) if *start.get_or_insert(n) == n)
            }) {
                continue;
            }
            let Some(start) = start else { continue };
            let span = i64::from(*end as i32) - i64::from(start as i32);
            let trips = span / i64::from(step);
            if !(2..=4).contains(&trips)
                || trips * i64::from(step) != span
                || cmp == Bin::GtS && step > 0
                || cmp == Bin::LtS && step < 0
            {
                continue;
            }
            let body = &r.blocks[head..=latch];
            let cost: usize = body.iter().map(|b| b.ops.len()).sum();
            let mut indexed = body.iter().filter(|b| {
                b.ops.iter().any(|op| match *op {
                    Op::Load { addr, size: 4, .. } | Op::Store { addr, size: 4, .. } => {
                        displacement(&b.ops, addr).is_some_and(|(p, _)| p == reg)
                    }
                    _ => false,
                })
            });
            if cost * trips as usize <= 2048 && indexed.nth(1).is_some() {
                return Some((latch as B, back.to));
            }
        }
    }
    None
}

/// A byte lookup with a small constant trip count. Removing the dispatch
/// input lets LLVM see the induction variable without asserting that the
/// loads, stores, or lookup table are independent. Only hint one loop per
/// function, bounding the cost of unrolling and the cold entry copy.
fn byte_lookup_loop(r: &Region, entry: usize) -> Option<B> {
    for (i, b) in r.blocks.iter().enumerate() {
        if i == entry || b.ops.len() > 128 {
            continue;
        }
        let [
            ..,
            Op::BrIf(cond, Target::Block(back)),
            Op::Br(Target::Block(exit)),
        ] = b.ops.as_slice()
        else {
            continue;
        };
        if back.to as usize != i || exit.to == back.to || back.poll.is_some() {
            continue;
        }
        let Op::Bin(Bin::Ne, next, zero) = b.ops[*cond as usize] else {
            continue;
        };
        let Some((param, -1)) = displacement(&b.ops, next) else {
            continue;
        };
        if back.args[param as usize] != next || !matches!(b.ops[zero as usize], Op::Const(0)) {
            continue;
        }
        let mut reads = 0;
        let mut writes = 0;
        if !b.ops[..b.ops.len() - 2].iter().all(|op| match op {
            Op::Param(_)
            | Op::Const(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Load { size: 4, .. } => true,
            Op::Load { size: 1, .. } => {
                reads += 1;
                true
            }
            Op::Store { size: 1, .. } => {
                writes += 1;
                true
            }
            _ => false,
        }) || reads != 2
            || writes != 1
        {
            continue;
        }
        let mut inputs = r
            .blocks
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .flat_map(|(_, block)| {
                block.ops.iter().filter_map(move |op| match op {
                    Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) if e.to == back.to => {
                        Some(&block.ops[e.args[param as usize] as usize])
                    }
                    _ => None,
                })
            });
        if matches!(inputs.next(), Some(Op::Const(4..=16))) && inputs.next().is_none() {
            return Some(back.to);
        }
    }
    None
}

/// Two descending byte streams. Express each address as a constant
/// host base plus the remaining count. The bounds check covers the
/// subtraction forming that base, including the unused count-zero
/// address. The table lookup can depend on earlier stores as usual.
#[derive(Clone, Copy)]
pub(super) struct ByteBases {
    head: B,
    count: u32,
    streams: [(V, u32, Option<u32>); 2],
}

impl ByteBases {
    /// Only byte_lookup_loop returns a self edge. It proves one input
    /// with a small positive constant count, decremented until zero.
    pub(super) fn find(r: &Region, (head, latch): (B, B)) -> Option<Self> {
        let b = &r.blocks[head as usize];
        if head != latch
            || r.split
            || !r.entries.contains(&(b.pc, head))
            || r.blocks
                .iter()
                .any(|b| matches!(b.ops.last(), Some(Op::Call(_))))
        {
            return None;
        }
        // A specialized divide or a second loop could emit several
        // versions of its outgoing edge. Require a single straight-line
        // predecessor so the two base definitions dominate every use.
        if !r.blocks.iter().any(|from| {
            matches!(&from.ops[..], [ops @ .., Op::Br(Target::Block(e))]
                if e.to == head && ops.iter().all(|op| matches!(op,
                    Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_)
                    | Op::Load { .. } | Op::Store { .. })))
        }) {
            return None;
        }
        let [.., Op::BrIf(cond, Target::Block(back)), _] = &b.ops[..] else {
            return None;
        };
        let ops = &b.ops;
        let Op::Bin(Bin::Ne, next, _) = ops[*cond as usize] else {
            return None;
        };
        let (count, _) = displacement(ops, next)?;
        let step = |v: V| {
            let Op::Param(k) = ops[v as usize] else {
                return None;
            };
            let (root, step) = displacement(ops, back.args[k as usize])?;
            (root == k).then_some((k, step))
        };
        let stream = |addr: V| {
            if let Some((i, -1)) = step(addr) {
                return Some((addr, i, None));
            }
            let Op::Bin(Bin::Add, a, b) = ops[addr as usize] else {
                return None;
            };
            match (step(a)?, step(b)?) {
                ((i, -1), (k, 0)) | ((k, 0), (i, -1)) => Some((addr, i, Some(k))),
                _ => None,
            }
        };
        let source = ops.iter().find_map(|op| match op {
            Op::Load { size: 1, addr, .. } => stream(*addr),
            _ => None,
        })?;
        let dest = ops.iter().find_map(|op| match op {
            Op::Store { size: 1, addr, .. } => stream(*addr),
            _ => None,
        })?;
        Some(Self {
            head,
            count,
            streams: [source, dest],
        })
    }

    fn guard(self, c: &mut Lx<'_>, args: &[String]) {
        let n = &args[self.count as usize];
        for (j, (_, k, extra)) in self.streams.iter().enumerate() {
            let top = &args[*k as usize];
            let other = extra.map_or("0", |p| &args[p as usize]);
            let _ = writeln!(
                c.body,
                "  %lookup{j}top = add i32 {top}, {other}
  %lookup{j}fits = icmp uge i32 %lookup{j}top, {n}
  %lookup{j}base = sub i32 %lookup{j}top, {n}
  %lookup{j}offset = zext i32 %lookup{j}base to i64
  %lookup{j} = getelementptr i8, ptr %mem, i64 %lookup{j}offset"
            );
        }
        c.body += "  %lookup_fits = and i1 %lookup0fits, %lookup1fits
  br i1 %lookup_fits, label %lookup_start, label %lookup_wrap, !prof !5\n";
        c.label("lookup_wrap".into());
        // The predecessor may have written memory already. Continue at
        // the first iteration, with its actual incoming register values.
        let pc = c.r.blocks[self.head as usize].pc;
        if c.row.is_some() {
            c.enter_mid(args, pc);
            c.label("lookup_start".into());
            return;
        }
        for (k, arg) in args.iter().enumerate() {
            c.store_state(param_off(k as u32), arg);
        }
        let pc = c.r.blocks[self.head as usize].pc;
        let _ = writeln!(
            c.body,
            "  %lookup_resume = tail call i64 @t_{:x}_resume(ptr %st, ptr %mem, i32 {pc})
  ret i64 %lookup_resume",
            c.r.pc
        );
        c.label("lookup_start".into());
    }
}

/// A short scalar loop carrying a product across successive byte reads.
/// This is a cost hint only. Keep every guest load, test and wrapping
/// pointer update in the loop and leave copies and polled loops alone.
pub(super) fn byte_product(b: &Block, id: B) -> bool {
    if b.ops.len() > 128 {
        return false;
    }
    let (mut byte, mut back) = (None, None);
    for op in &b.ops {
        match op {
            Op::Param(_)
            | Op::Const(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Select(..) => {}
            Op::Load { size: 1, addr, .. } if byte.is_none() => byte = Some(*addr),
            Op::BrIf(_, Target::Block(e)) if back.is_none() && e.poll.is_none() && e.to == id => {
                back = Some(e)
            }
            Op::Br(Target::Block(e)) if e.poll.is_none() && e.to != id => {}
            _ => return false,
        }
    }
    let (Some(addr), Some(back)) = (byte, back) else {
        return false;
    };
    let Some((ptr, _)) = displacement(&b.ops, addr) else {
        return false;
    };
    displacement(&b.ops, back.args[ptr as usize]) == Some((ptr, 1))
        && back.args[..P_FLAGS as usize]
            .iter()
            .any(|&v| matches!(b.ops[v as usize], Op::Bin(Bin::Mul, ..)))
}

const MIN_ACCESSES: usize = 5;

fn ranges(b: &Block) -> BTreeMap<u32, (i32, i32, usize)> {
    repeated_ranges(b, MIN_ACCESSES)
}

fn repeated_ranges(b: &Block, minimum: usize) -> BTreeMap<u32, (i32, i32, usize)> {
    let mut ranges = all_ranges(b);
    // Amortise the check over several distinct accesses.
    ranges.retain(|_, (lo, hi, count)| *count >= minimum && *lo < *hi);
    ranges
}

/// Guest accesses that participate in the displacement proof. Include
/// both operands of a possible alias, including absolute stores.
fn memory(op: &Op) -> Option<(V, u32)> {
    match *op {
        Op::X87(
            X87::LoadF64(a)
            | X87::StoreF64(a)
            | X87::Arith(_, _, FSrc::Mem64(a))
            | X87::Com(FSrc::Mem64(a)),
        ) => Some((a, 8)),
        Op::Load { addr, size, .. } | Op::Store { addr, size, .. } => Some((addr, u32::from(size))),
        _ => None,
    }
}

fn all_ranges(b: &Block) -> BTreeMap<u32, (i32, i32, usize)> {
    let mut ranges = BTreeMap::new();
    for (a, _) in b.ops.iter().filter_map(memory) {
        if let Some((k, offset)) = displacement(&b.ops, a) {
            let (lo, hi, count) = ranges.entry(k).or_insert((offset, offset, 0));
            *lo = offset.min(*lo);
            *hi = offset.max(*hi);
            *count += 1;
        }
    }
    ranges
}

/// Amortize a single ESP guard over a wrapper that both saves registers
/// and accesses arguments. Other bases would require additional checks.
pub(super) fn stack_frame(b: &Block) -> bool {
    let ranges = ranges(b);
    ranges.len() == 1 && ranges.get(&6).is_some_and(|r| r.2 >= 7)
}

impl Lx<'_> {
    pub(super) fn guest_volatile(&self) -> &'static str {
        if self.preserve_accesses {
            "volatile "
        } else {
            ""
        }
    }
    pub(super) fn check_displacements(&mut self) {
        let bi = self.bi;
        let b = &self.r.blocks[bi];
        let ranges = ranges(b);
        if ranges.is_empty() {
            return;
        }
        if !self.r.entries.contains(&(b.pc, bi as B)) {
            return;
        }
        let mut ok = "true".to_string();
        for (&k, &(lo, hi, _)) in &ranges {
            let (lo, hi) = (lo.min(0), hi.max(0));
            let name = format!("%b{bi}_base{k}");
            // lo <= 0 <= hi. In unsigned arithmetic the accepted interval
            // is [-lo, UINT_MAX-hi]. Bias its lower bound down to zero.
            let limit = u32::MAX - hi.wrapping_sub(lo) as u32;
            let _ = writeln!(
                self.body,
                "  {name}low = add i32 %b{bi}_p{k}, {lo}\n  {name}fits = icmp ule i32 {name}low, {limit}\n  {name}ok = and i1 {ok}, {name}fits"
            );
            ok = format!("{name}ok");
        }
        let _ = writeln!(
            self.body,
            "  br i1 {ok}, label %b{bi}_linear, label %b{bi}_wrap, !prof !5"
        );
        self.label(format!("b{bi}_wrap"));
        self.resume_block(&format!("b{bi}"), &format!("wrap{bi}"));
        self.label(format!("b{bi}_linear"));
        for &k in ranges.keys() {
            self.linear_base(k);
        }
    }

    pub(super) fn resume_block(&mut self, name: &str, _tag: &str) {
        let bi = self.bi;
        let b = &self.r.blocks[bi];
        if self.row.is_some() {
            let args: Vec<_> = (0..NP).map(|k| format!("%b{bi}_p{k}")).collect();
            return self.enter_mid(&args, b.pc);
        }
        for k in 0..NP as u32 {
            if self.dirty & (1 << k) != 0 {
                self.store_state(param_off(k), &format!("%b{bi}_p{k}"));
            }
        }
        // The cold copy has the function's own parameters.
        let mut params = "ptr %st".to_string();
        if self.private_regs {
            params += ", ptr %leaf_regs";
        }
        if self.borrowed_check {
            params += ", ptr %checked";
        }
        let _ = writeln!(
            self.body,
            "  %{name}_resume = tail call i64 @t_{:x}_resume({params}, ptr %mem, i32 {})\n  ret i64 %{name}_resume",
            self.r.pc, b.pc
        );
    }

    fn linear_base(&mut self, k: u32) {
        let bi = self.bi;
        self.linear_bases |= 1 << k;
        let z = self.zext_i32(&format!("%b{bi}_p{k}"), &format!("%b{bi}_base{k}z"));
        let _ = writeln!(
            self.body,
            "  %b{bi}_base{k} = getelementptr i8, ptr %mem, i64 {z}"
        );
    }

    pub(super) fn check_byte_bases(&mut self, to: B, args: &[String]) {
        if let Some(plan) = self.byte_bases
            && to == plan.head
            && self.bi != to as usize
        {
            plan.guard(self, args);
        }
    }

    /// Whether address interning can safely read from `addr_cache`.
    pub(super) fn can_read_addr_cache(&self) -> bool {
        self.fast.is_empty() && self.copy_flags.is_none() && self.index_alias.is_none()
    }

    /// Whether address interning can safely write new entries to `addr_cache`
    /// (must dominate all subsequent ops in the block).
    pub(super) fn can_write_addr_cache(&self) -> bool {
        self.cache_write && self.can_read_addr_cache()
    }

    /// Return a zero-extended `i64` SSA name for `val` (`i32`), reusing any cached
    /// representative or emitting `zext i32 {val} to i64` as `{fallback_name}`.
    pub(super) fn zext_i32(&mut self, val: &str, fallback_name: &str) -> String {
        if let Ok(n) = val.parse::<i32>() {
            return u64::from(n as u32).to_string();
        }
        if self.can_read_addr_cache()
            && let Some(z) = self.addr_cache.zexts.get(val)
        {
            return z.clone();
        }
        let name = if self.can_write_addr_cache() {
            self.addr_cache.next_id += 1;
            format!("%b{}_az{}", self.bi, self.addr_cache.next_id)
        } else {
            fallback_name.to_string()
        };
        let _ = writeln!(self.body, "  {name} = zext i32 {val} to i64");
        if self.can_write_addr_cache() {
            self.addr_cache.zexts.insert(val.to_string(), name.clone());
        }
        name
    }

    /// Interned `getelementptr i8, ptr {mem_base}, i64 {offset_i64}`.
    fn intern_base_ptr(
        &mut self,
        mem_base: &str,
        offset_i64: &str,
        is_flat: bool,
        fallback_name: &str,
    ) -> String {
        let key = (mem_base.to_string(), offset_i64.to_string());
        if self.can_read_addr_cache()
            && let Some(p) = self.addr_cache.base_ptrs.get(&key)
        {
            return p.clone();
        }
        let name = if self.can_write_addr_cache() {
            self.addr_cache.next_id += 1;
            let suffix = if is_flat { "flat" } else { "" };
            format!("%b{}_ar{}{suffix}", self.bi, self.addr_cache.next_id)
        } else {
            fallback_name.to_string()
        };
        let _ = writeln!(
            self.body,
            "  {name} = getelementptr i8, ptr {mem_base}, i64 {offset_i64}"
        );
        if self.can_write_addr_cache() {
            self.addr_cache.base_ptrs.insert(key, name.clone());
        }
        name
    }

    /// Interned `getelementptr i8, ptr {base_ptr}, i64 {disp}`.
    fn intern_final_ptr(&mut self, base_ptr: &str, disp: i64, fallback_name: &str) -> String {
        if disp == 0 {
            return base_ptr.to_string();
        }
        let key = (base_ptr.to_string(), disp);
        if self.can_read_addr_cache()
            && let Some(p) = self.addr_cache.final_ptrs.get(&key)
        {
            return p.clone();
        }
        let name = if self.can_write_addr_cache() {
            self.addr_cache.next_id += 1;
            format!("%b{}_ap{}", self.bi, self.addr_cache.next_id)
        } else {
            fallback_name.to_string()
        };
        let _ = writeln!(
            self.body,
            "  {name} = getelementptr i8, ptr {base_ptr}, i64 {disp}"
        );
        if self.can_write_addr_cache() {
            self.addr_cache.final_ptrs.insert(key, name.clone());
        }
        name
    }

    /// Interned 32-bit scaled index `shl i32 {val(x)}, {shift}`.
    fn intern_scaled_i32(&mut self, x: V, shift: u32, fallback_name: &str) -> String {
        if shift == 0 {
            return self.val(x);
        }
        let key = (x, shift);
        if self.can_read_addr_cache()
            && let Some(s) = self.addr_cache.scaled_i32.get(&key)
        {
            return s.clone();
        }
        let xv = self.val(x);
        let name = if self.can_write_addr_cache() {
            self.addr_cache.next_id += 1;
            format!("%b{}_as{}", self.bi, self.addr_cache.next_id)
        } else {
            fallback_name.to_string()
        };
        let _ = writeln!(self.body, "  {name} = shl i32 {xv}, {shift}");
        if self.can_write_addr_cache() {
            self.addr_cache.scaled_i32.insert(key, name.clone());
        }
        name
    }

    /// Interned 32-bit root value `(base + (index << shift)) mod 2^32`.
    fn intern_root_i32(&mut self, root: Root, me: &str, index: &str) -> String {
        match (root.base, root.index) {
            (Some(b), None) => self.val(b),
            (None, Some((x, shift))) => self.intern_scaled_i32(x, shift, &format!("{me}{index}s")),
            (Some(b), Some((x, shift))) => {
                if self.can_read_addr_cache()
                    && let Some(r) = self.addr_cache.roots_i32.get(&root)
                {
                    return r.clone();
                }
                let bv = self.val(b);
                let other = self.intern_scaled_i32(x, shift, &format!("{me}{index}s"));
                let name = if self.can_write_addr_cache() {
                    self.addr_cache.next_id += 1;
                    format!("%b{}_a32_{}", self.bi, self.addr_cache.next_id)
                } else {
                    format!("{me}{index}r")
                };
                let _ = writeln!(self.body, "  {name} = add i32 {bv}, {other}");
                if self.can_write_addr_cache() {
                    self.addr_cache.roots_i32.insert(root, name.clone());
                }
                name
            }
            (None, None) => "0".into(),
        }
    }

    /// Emit `Addresses::Checked` dynamic assertion comparing `exact` (`i32`) against
    /// widened `i64` byte offset `widened_i64`.
    fn emit_addr_check(&mut self, exact: &str, widened_i64: &str, tag: &str) {
        self.declare("declare void @llvm.trap()".into());
        self.declare(ADDR_SAME.into());
        let w = self.zext_i32(exact, &format!("{tag}w"));
        let _ = writeln!(
            self.body,
            "  call void @tcir_addr_same(i64 {w}, i64 {widened_i64})"
        );
    }

    /// The guest address `addr + below` as a root and the constant that
    /// Addresses::Flat adds outside the 32-bit sum, if it takes that form.
    /// (`apart` is of the block being emitted; for a callback's latch in
    /// its caller's block it only picks another form.)
    fn flat(&self, addr: V, below: i32) -> Option<(Root, i32)> {
        if self.addresses == Addresses::Wrapping {
            return None;
        }
        let ops = &self.r.blocks[self.bi].ops;
        let (root, c) = root_offset(ops, addr);
        let c = c.wrapping_add(below);
        let flat = !root.is_const()
            && c != 0
            && (-FLAT_MAX..=FLAT_MAX).contains(&c)
            && !self.apart.contains(&(root, c));
        flat.then_some((root, c))
    }

    /// Emit a provably wrap-free constant-base + bounded-index address:
    /// `%mem + (zext(x) << shift) + disp_u` (using `disp32` when `disp_u <= i32::MAX`,
    /// or `biased = %mem + disp_u` when outside signed `disp32`).
    fn bounded_const_ptr(
        &mut self,
        x: V,
        shift: u32,
        disp: i32,
        exact: &str,
        [me, index, ptr]: [&str; 3],
    ) -> String {
        let disp_u = u64::from(disp as u32);
        let xv = self.val(x);
        let xz = self.zext_i32(&xv, &format!("{me}{index}"));
        let ix = if shift == 0 {
            xz
        } else {
            let key = (xz.clone(), shift);
            if self.can_read_addr_cache()
                && let Some(s) = self.addr_cache.scaled_i64.get(&key)
            {
                s.clone()
            } else {
                let name = if self.can_write_addr_cache() {
                    self.addr_cache.next_id += 1;
                    format!("%b{}_as64_{}", self.bi, self.addr_cache.next_id)
                } else {
                    format!("{me}{index}s64")
                };
                let _ = writeln!(self.body, "  {name} = shl i64 {xz}, {shift}");
                if self.can_write_addr_cache() {
                    self.addr_cache.scaled_i64.insert(key, name.clone());
                }
                name
            }
        };
        if self.addresses == Addresses::Checked {
            let widened = if disp_u == 0 {
                ix.clone()
            } else {
                let f = format!("%{}", self.fresh("af"));
                let _ = writeln!(self.body, "  {f} = add i64 {ix}, {disp_u}");
                f
            };
            self.emit_addr_check(exact, &widened, &format!("{me}{index}"));
        }
        if disp_u == 0 {
            return self.intern_base_ptr("%mem", &ix, false, &format!("{me}{ptr}"));
        }
        if disp_u <= i32::MAX as u64 {
            let p0 = self.intern_base_ptr("%mem", &ix, false, &format!("{me}{ptr}b"));
            self.intern_final_ptr(&p0, disp_u as i64, &format!("{me}{ptr}"))
        } else {
            // Displacement outside signed disp32: include it in an interned biased base.
            let biased =
                self.intern_base_ptr("%mem", &disp_u.to_string(), false, &format!("{me}{ptr}b"));
            self.intern_base_ptr(&biased, &ix, false, &format!("{me}{ptr}"))
        }
    }

    /// The host pointer `{me}{ptr}` of the guest address `addr + below`,
    /// in the form guest_ptr documents, and nothing but that form: no
    /// check made for other accesses applies. `exact` is the guest's own
    /// 32-bit sum.
    fn plain_ptr(&mut self, addr: V, below: i32, exact: &str, names: [&str; 3]) -> String {
        let [me, index, ptr] = names;
        if below == 0
            && self.fast.is_empty()
            && self.addresses != Addresses::Wrapping
            && let Some((base, d)) = self.frame.slot(self.at, addr)
            && (-FLAT_MAX..=FLAT_MAX).contains(&d)
        {
            let base = base.to_string();
            return self.flat_ptr(&base, d, exact, names, d != 0);
        }
        let ops = &self.r.blocks[self.bi].ops;
        let (root, raw_c) = root_offset(ops, addr);
        let c = raw_c.wrapping_add(below);
        if root.is_const() {
            let disp_u = u64::from(c as u32).to_string();
            return self.intern_base_ptr("%mem", &disp_u, false, &format!("{me}{ptr}"));
        }
        if self.addresses != Addresses::Wrapping {
            if let Some((root, c)) = self.flat(addr, below) {
                let base = self.intern_root_i32(root, me, index);
                return self.flat_ptr(&base, c, exact, names, true);
            }
            if c == 0 && !self.apart.contains(&(root, 0)) {
                let is_flat = self.addr_cache.flat_roots.contains(&root);
                let base = self.intern_root_i32(root, me, index);
                return self.flat_ptr(&base, 0, exact, names, is_flat);
            }
            // Constant base + bounded single register or bounded scaled index:
            // proved wrap-free in u32, so the widened sum equals zext(guest_ea).
            match (root.base, root.index) {
                (Some(x), None)
                    if !self.apart.contains(&(root, c)) && bounded_const_index(ops, x, 0, c) =>
                {
                    return self.bounded_const_ptr(x, 0, c, exact, names);
                }
                (None, Some((x, shift)))
                    if !self.apart.contains(&(root, c))
                        && bounded_const_index(ops, x, shift, c) =>
                {
                    return self.bounded_const_ptr(x, shift, c, exact, names);
                }
                _ => {}
            }
        }
        let z = self.zext_i32(exact, &format!("{me}{index}"));
        self.intern_base_ptr("%mem", &z, false, &format!("{me}{ptr}"))
    }

    /// Where a call's return address goes: `{me}sp`, four below the
    /// outgoing ESP `sp`. The same form as guest_ptr's, so that another
    /// access to the slot is visibly the same address.
    pub(super) fn return_slot(&mut self, sp: V, me: &str) -> String {
        self.plain_ptr(sp, -4, &format!("{me}sp"), [me, "spz", "spp"])
    }

    /// The operand of an 8- or 16-byte integer access, which the
    /// displacement checks behind guest_ptr's other forms leave out.
    pub(super) fn wide_ptr(&mut self, addr: V, me: &str) -> String {
        let exact = self.val(addr);
        self.plain_ptr(addr, 0, &exact, [me, "a", "p"])
    }

    /// `%mem + zext(base) + d` as an interned pointer. `exact` is the guest's own
    /// 32-bit sum, compared first under Addresses::Checked. No `inbounds`
    /// or `nuw` on either step: where the sum wraps, a 32-bit target must
    /// wrap with it (wasm folds only a non-wrapping constant into the
    /// access's offset, which does not wrap).
    fn flat_ptr(
        &mut self,
        base: &str,
        d: i32,
        exact: &str,
        [me, index, ptr]: [&str; 3],
        is_flat: bool,
    ) -> String {
        let z = self.zext_i32(base, &format!("{me}{index}"));
        let base_ptr = self.intern_base_ptr("%mem", &z, is_flat, &format!("{me}{ptr}flat"));
        if d == 0 {
            return base_ptr;
        }
        let key = (base_ptr.clone(), i64::from(d));
        if self.can_read_addr_cache()
            && let Some(p) = self.addr_cache.final_ptrs.get(&key)
        {
            return p.clone();
        }
        if self.addresses == Addresses::Checked {
            // A call, not a branch: callers name their own blocks in PHIs.
            let f = format!("%{}", self.fresh("af"));
            let _ = writeln!(self.body, "  {f} = add i64 {z}, {d}");
            self.emit_addr_check(exact, &f, &format!("{me}{index}"));
        }
        self.intern_final_ptr(&base_ptr, i64::from(d), &format!("{me}{ptr}"))
    }

    /// Share the base only for address operands covered by check_displacements.
    /// Keep the short scalar operand names stable in unchanged modules.
    ///
    /// Otherwise, under Addresses::Flat, an address `r + c` with a constant
    /// 0 < |c| <= FLAT_MAX is `%mem + zext(r) + c`, which a host addressing
    /// mode holds: the wrapping form costs an instruction to form r + c
    /// first. A field or stack slot is then one expression in every block
    /// that has the same r. r is a value or the 32-bit sum of two
    /// (root_offset: a base and a scaled index, whose sum can wrap and so
    /// stays 32-bit; several fields then share it).
    ///
    /// The two forms differ only where r + c leaves the 32-bit range: the
    /// wrapping form then touches the other end of the guest (its first
    /// 64 KiB going up, its last going down), this one the bytes the
    /// runtime reserves beyond the end that was crossed. tc asks for it
    /// only where neither end is memory the program has (tc tcir.rs
    /// flat_addresses):
    ///  - a 32-bit Windows image. Windows maps nothing in the first 64 KiB
    ///    (the null page and the rest of its allocation unit) or the last
    ///    (the kernel's), nor does the runtime (mapping.rs LOWEST_AUTO, the
    ///    image's own mappings checked by tc), so a program that runs on
    ///    Windows forms such an address only for an access that faults.
    ///    The runtime raises no exception for one in either form, and the
    ///    reserve in front has the protection of the guest's top
    ///    (runtime memory.rs NATIVE_GUARD, winapi crash.rs guard_guest). A
    ///    null pointer's own field, [0 + c] with c > 0, crosses nothing:
    ///    one address in both forms;
    ///  - not a DOS program: its first 64 KiB hold the BIOS data area and
    ///    the interrupt vectors, and a real mode or flat pointer may wrap
    ///    into them on purpose;
    ///  - no runtime feature that gives meaning to an access there:
    ///    null_page_check reports accesses in the null page, guest-fold
    ///    maps high addresses onto low ones. IR mode refuses to build
    ///    with either (runtime ir_mode_check!), and this depends on it.
    ///
    /// On a 32-bit target (wasm32) the host pointer itself wraps, both
    /// forms are the same address and nothing is reserved (flat_ptr keeps
    /// it so). No step of a guest address carries `inbounds` or `nuw`, here
    /// or anywhere else in the shared text: with either flag llc for wasm32
    /// folds the constant into the access's offset operand, which is added
    /// without wrapping, and the access traps where the guest's sum wraps
    /// (tests_tcexec_addr.rs guest_steps_may_wrap and
    /// wasm32_adds_the_constant_before_the_access).
    ///
    /// The JIT keeps Addresses::Wrapping, and so does one of two
    /// neighbouring words that hold neighbouring registers
    /// (neighbours_apart).
    pub(super) fn guest_ptr(&mut self, addr: V, me: &str, wide: bool) -> String {
        let (index, ptr) = if wide { ("addr", "mem") } else { ("a", "p") };
        if let Some(plan) = self.byte_bases
            && plan.head as usize == self.bi
            && let Some(j) = plan.streams.iter().position(|&(v, ..)| v == addr)
        {
            let count = format!("%b{}_p{}", self.bi, plan.count);
            let z = self.zext_i32(&count, &format!("{me}{index}"));
            return self.intern_base_ptr(&format!("%lookup{j}"), &z, false, &format!("{me}{ptr}"));
        } else if self.linear_bases != 0
            && let Some((k, offset)) = displacement(&self.r.blocks[self.bi].ops, addr)
            && self.linear_bases & (1 << k) != 0
        {
            return self.intern_final_ptr(
                &format!("%b{}_base{k}", self.bi),
                i64::from(offset),
                &format!("{me}{ptr}"),
            );
        } else {
            let exact = self.val(addr);
            return self.plain_ptr(addr, 0, &exact, [me, index, ptr]);
        }
    }
}
