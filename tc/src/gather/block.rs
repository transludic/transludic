//! Decoding of basic blocks -- sequences of instructions that have no
//! internal control flow.
//!
//! The larger gathering process repeatedly invokes this to actually parse the
//! instruction stream.

use std::collections::{HashMap, HashSet};

use crate::Instr;

use super::{IP, Traverse};

/// If the instruction looks like
///   foo [x]
/// where x is a constant, return the value of x.
fn is_abs_memory_ref(instr: &iced_x86::Instruction) -> Option<u32> {
    let iced_x86::OpKind::Memory = instr.op0_kind() else {
        return None;
    };
    // 64-bit code: `call [rip+X]` (imports) addresses X relative to the next instruction.
    if instr.is_ip_rel_memory_operand() {
        return Some(instr.ip_rel_memory_address() as u32);
    }
    let iced_x86::Register::None = instr.memory_base() else {
        return None;
    };
    let iced_x86::Register::None = instr.memory_index() else {
        return None;
    };
    Some(instr.memory_displacement32())
}

/// If the instruction looks like a switch dispatch
///   jmp/call [reg*4 + table]
/// where table is a constant, return the address of the table and the register
/// indexing it.
fn is_jump_table_ref(instr: &iced_x86::Instruction) -> Option<(u32, iced_x86::Register)> {
    let iced_x86::OpKind::Memory = instr.op0_kind() else {
        return None;
    };
    let iced_x86::Register::None = instr.memory_base() else {
        return None;
    };
    if instr.memory_index() == iced_x86::Register::None {
        return None;
    }
    if instr.memory_index_scale() != 4 {
        return None;
    }
    let table = instr.memory_displacement32();
    if table < 0x1000 {
        return None;
    }
    Some((table, instr.memory_index()))
}

/// If the instruction looks like a pre-shifted table dispatch
///   jmp/call [reg + table]
/// where `table` is a constant and `reg` is an unscaled base or index register, return the
/// address of the table and `reg`.
fn is_base_table_ref(instr: &iced_x86::Instruction) -> Option<(u32, iced_x86::Register)> {
    let iced_x86::OpKind::Memory = instr.op0_kind() else {
        return None;
    };
    let reg = match (
        instr.memory_base(),
        instr.memory_index(),
        instr.memory_index_scale(),
    ) {
        (base, iced_x86::Register::None, _) if base != iced_x86::Register::None => base,
        (iced_x86::Register::None, idx, 1) if idx != iced_x86::Register::None => idx,
        _ => return None,
    };
    let table = instr.memory_displacement32();
    if table < 0x1000 {
        return None;
    }
    Some((table, reg))
}

/// If the instruction looks like
///   lea reg, [x + index*scale]  or  lea reg, [x + reg]
/// where x is in `code`, return x: with an indirect jmp after it, a jump into an unrolled loop
/// that ends at x (see gather/unrolled.rs).
fn is_code_lea(instr: &iced_x86::Instruction, code: &std::ops::Range<u32>) -> Option<u32> {
    if instr.mnemonic() != iced_x86::Mnemonic::Lea {
        return None;
    }
    if instr.memory_base() == iced_x86::Register::None
        && instr.memory_index() == iced_x86::Register::None
        || instr.is_ip_rel_memory_operand()
    {
        return None;
    }
    let x = instr.memory_displacement32();
    code.contains(&x).then_some(x)
}

/// If the instruction bounds a register to a small range — `and reg, mask` or
/// `cmp reg, limit` — return how many values it can then hold. Compilers emit
/// one of these right before a switch dispatch, which tells us exactly how long
/// the jump table is.
fn is_index_bound(instr: &iced_x86::Instruction) -> Option<(iced_x86::Register, usize)> {
    use iced_x86::Mnemonic::*;
    if !matches!(instr.mnemonic(), And | Cmp) {
        return None;
    }
    if instr.op0_kind() != iced_x86::OpKind::Register {
        return None;
    }
    let imm = match instr.op1_kind() {
        iced_x86::OpKind::Immediate8 => instr.immediate8() as u32,
        iced_x86::OpKind::Immediate8to32 => instr.immediate8to32() as u32,
        iced_x86::OpKind::Immediate32 => instr.immediate32(),
        iced_x86::OpKind::Immediate8to64 => u32::try_from(instr.immediate8to64() as u64).ok()?,
        iced_x86::OpKind::Immediate32to64 => u32::try_from(instr.immediate32to64() as u64).ok()?,
        _ => return None,
    };
    // An `and` masks to 0..=mask, a `cmp` guards indices 0..=limit; both give
    // the same count. Anything large is not a switch bound.
    let count = (imm as usize).checked_add(1)?;
    if count > 1024 {
        return None;
    }
    // A mask only bounds the index if it is contiguous: `and eax, 0x30` leaves
    // values up to 0x30, not 0x31 of them.
    if instr.mnemonic() == And && !count.is_power_of_two() {
        return None;
    }
    // Masking a sub-register says nothing about the register the dispatch
    // indexes with: `and al, 0xf` leaves the rest of eax untouched. Keyed by
    // the full register, which is how the dispatch looks it up.
    let reg = instr.op0_register();
    if reg != reg.full_register32() && reg != reg.full_register() {
        return None;
    }
    Some((reg.full_register(), count))
}

/// 64-bit code: an 8- or 16-bit sub-register bound (`cmp dl, limit` or `and dx, mask`).
/// Never used directly to bound an index (upper bits may be nonzero), only transferred to the
/// full register by a subsequent zero-extending `movzx`.
fn is_sub_index_bound(instr: &iced_x86::Instruction) -> Option<(iced_x86::Register, usize)> {
    use iced_x86::Mnemonic::*;
    if !matches!(instr.mnemonic(), And | Cmp) {
        return None;
    }
    if instr.op0_kind() != iced_x86::OpKind::Register {
        return None;
    }
    let reg = instr.op0_register();
    if !matches!(reg.size(), 1 | 2) {
        return None;
    }
    let imm = match instr.op1_kind() {
        iced_x86::OpKind::Immediate8 => instr.immediate8() as u32,
        // H405: sign-extend 8-to-16 immediate (`cmp dx, -1` is 0xFFFF -> None, not 255 -> 256).
        iced_x86::OpKind::Immediate8to16 => instr.immediate8to16() as u16 as u32,
        iced_x86::OpKind::Immediate16 => instr.immediate16() as u32,
        _ => return None,
    };
    let count = (imm as usize).checked_add(1)?;
    if count > 1024 {
        return None;
    }
    if instr.mnemonic() == And && !count.is_power_of_two() {
        return None;
    }
    Some((reg, count))
}

/// 64-bit code: what is known about registers at a point in the code, carried along the
/// branches gather follows. x64 switch dispatch addresses its table through a register
/// loaded with `lea reg, [rip+X]` (the table, or the image base for MSVC), often before the
/// loop the switch is in, so a single block doesn't show it.
#[derive(Clone, Default)]
pub struct EdgeState {
    /// Full register -> constant address it holds.
    consts: HashMap<iced_x86::Register, u64>,
    /// Full register -> how many values a bounds check before the switch leaves it.
    bounds: HashMap<iced_x86::Register, usize>,
    /// 8- or 16-bit sub-register -> how many values a bounds check leaves it (becomes a
    /// full-register bound on `movzx`).
    sub_bounds: HashMap<iced_x86::Register, usize>,
}

impl EdgeState {
    /// Keep what both paths agree on.
    pub(super) fn merge(&mut self, other: &EdgeState) {
        self.consts.retain(|r, v| other.consts.get(r) == Some(v));
        self.bounds.retain(|r, v| other.bounds.get(r) == Some(v));
        self.sub_bounds
            .retain(|r, v| other.sub_bounds.get(r) == Some(v));
    }

    fn kill(&mut self, reg: iced_x86::Register) {
        let reg = reg.full_register();
        self.consts.remove(&reg);
        self.bounds.remove(&reg);
        self.sub_bounds.retain(|r, _| r.full_register() != reg);
    }

    /// Keep only known register addresses (`consts`), dropping index bounds (`bounds` and
    /// `sub_bounds`). Passed from a 64-bit switch block to its case labels so shared base
    /// registers such as `lea r15, [__ImageBase]` survive while path-specific bounds are
    /// cleared (H122).
    pub(super) fn consts_only(&self) -> EdgeState {
        EdgeState {
            consts: self.consts.clone(),
            bounds: HashMap::new(),
            sub_bounds: HashMap::new(),
        }
    }
}

/// x64 switch dispatch in progress: `movsxd/mov dest, dword [base + index*4 + disp]` (an
/// entry of a table of offsets from `base`), then `add dest, base`, then `jmp dest`; or
/// `add base, dest`, then `jmp base` (`dest` is then the register with the sum).
/// clang's tables hold offsets from the table itself (disp 0); MSVC's hold RVAs, with the
/// image base in `base`.
#[derive(Clone, Copy)]
struct TableLoad {
    dest: iced_x86::Register,
    table: u32,
    base: u64,
    count: Option<usize>,
    added: bool,
}

/// 32-bit code: register facts carried along incoming branches.
#[derive(Clone, Default)]
pub struct EdgeState32 {
    /// Full register -> shift state: 1 = multiple of 2, 2 = multiple of 4, 3 = over-scaled
    /// (stride > 4 or non-4 multiple such as `lea r, [x + x*4]`, not eligible for stride-4
    /// table indexing).
    scaled: HashMap<iced_x86::Register, u8>,
    /// Full register -> how many table entries a bounds check (`and` or `cmp` + branch)
    /// limits it to.
    pub(super) bounds: HashMap<iced_x86::Register, usize>,
}

impl EdgeState32 {
    /// Keep only what both incoming paths agree on.
    fn merge(&mut self, other: &EdgeState32) {
        self.scaled.retain(|r, v| other.scaled.get(r) == Some(v));
        self.bounds.retain(|r, v| other.bounds.get(r) == Some(v));
    }
}

/// Entry count implied by an unsigned comparison `cmp reg, limit` on the bounded side of a
/// conditional branch: `inclusive` is `reg <= limit` (`ja` fallthrough / `jbe` taken),
/// `!inclusive` is `reg < limit` (`jae` fallthrough / `jb` taken). For a register already
/// scaled by `1 << scale` (`scale` in 0..=2), divides the maximum byte offset by the scale
/// so non-multiple-of-4 limits (e.g. `cmp esi, 7` -> 2 entries) aren't inflated 4x (H96).
fn cmp_bound(limit: u32, scale: u8, inclusive: bool) -> Option<usize> {
    if scale > 2 {
        return None;
    }
    let max_val = if inclusive {
        limit
    } else {
        limit.checked_sub(1)?
    };
    let count = ((max_val >> scale) as usize).checked_add(1)?;
    (count <= 1024).then_some(count)
}

/// Provenance of a 32-bit index bound: `SameBlock` when proved inside the current basic block
/// (valid regardless of other incoming edges, as on `main`), `Entry(reg)` when inherited from
/// `edge_states32[block_addr].bounds[reg]`, or `CrossBlockUnverified` when derived from a
/// cross-block scaled register (H103).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoundOrigin {
    SameBlock,
    Entry(iced_x86::Register),
    CrossBlockUnverified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IndexBound {
    count: usize,
    origin: BoundOrigin,
}

/// A 32-bit indirect jump/call table found while decoding a block.
#[derive(Clone, Copy)]
struct FoundTable {
    ip: u32,
    table: u32,
    bound: Option<IndexBound>,
    is_call: bool,
    /// True only for a direct `jmp/call [idx*4 + table]` memory operand (not a pre-shifted
    /// register or register-loaded table from `track32_table`, which never proves contiguous
    /// 4-byte stride for an indirect `jmp`, H85).
    direct_scale4: bool,
}

/// Registers the Win32 calling conventions (cdecl/stdcall/fastcall/thiscall) let a callee change.
const VOLATILE32: [iced_x86::Register; 3] = {
    use iced_x86::Register::*;
    [RAX, RCX, RDX]
};

/// Registers the Win64 calling convention lets a callee change.
const VOLATILE64: [iced_x86::Register; 7] = {
    use iced_x86::Register::*;
    [RAX, RCX, RDX, R8, R9, R10, R11]
};

/// Data gathered while decoding one block.
pub struct BlockDecoder<'a, 'b> {
    traverse: &'a mut Traverse<'b>,
    block_ip: IP,

    // Code addresses noticed along the way, processed after the decode loop
    // (decoding borrows self.mem).
    found_tables: Vec<FoundTable>,
    // Index bounds seen so far in this block, keyed by register.
    index_bounds: HashMap<iced_x86::Register, IndexBound>,
    /// 32-bit code: full register -> shift state (1: x2, 2: x4, 3: over-scaled >4).
    scaled: HashMap<iced_x86::Register, u8>,
    /// 32-bit code: most recent `cmp reg, imm` whose flags are still live:
    /// (full register, immediate limit, scale of `reg` at the `cmp`).
    pending_cmp: Option<(iced_x86::Register, u32, u8)>,
    /// 32-bit code: register loaded from a table (`mov reg, [idx*4 + table]` or pre-shifted
    /// `mov reg, [scaled + table]`): (table address, known length).
    table_reg: HashMap<iced_x86::Register, (u32, Option<IndexBound>)>,
    /// Code addresses computed by `lea` so far in this block (is_code_lea).
    code_leas: Vec<u32>,
    /// The ones an indirect jmp followed: ends of unrolled loops.
    unrolled: Vec<u32>,
    /// 64-bit code: register facts at the current instruction (see EdgeState).
    state: EdgeState,
    table_load: Option<TableLoad>,
    /// x64 switch tables found: (jmp address, table, base its offsets are relative to,
    /// entry count if known).
    found_rel_tables: Vec<(u32, u32, u32, Option<usize>)>,
}

impl<'a, 'b> BlockDecoder<'a, 'b> {
    pub fn new(traverse: &'a mut Traverse<'b>, block_ip: IP) -> Self {
        BlockDecoder {
            traverse,
            block_ip,
            found_tables: Default::default(),
            index_bounds: Default::default(),
            scaled: Default::default(),
            pending_cmp: None,
            table_reg: Default::default(),
            code_leas: Default::default(),
            unrolled: Default::default(),
            state: Default::default(),
            table_load: None,
            found_rel_tables: Default::default(),
        }
    }

    fn is64(&self) -> bool {
        self.traverse.module.bitness() == 64
    }

    /// Pass register facts at a branch to its target.
    fn pass_state(&mut self, target: u32) {
        self.pass_state_with_bound(target, None);
    }

    /// Pass register facts at a branch to `target`, optionally adding a 32-bit comparison
    /// bound implied on that side of a conditional branch (H96).
    fn pass_state_with_bound(
        &mut self,
        target: u32,
        extra_bound: Option<(iced_x86::Register, usize)>,
    ) {
        if self.is64() {
            self.traverse.merge_edge_state64(target, &self.state);
        } else if !self.traverse.module.segment_addressed() {
            let mut state = EdgeState32 {
                scaled: self.scaled.clone(),
                bounds: self
                    .index_bounds
                    .iter()
                    .map(|(&r, b)| (r, b.count))
                    .collect(),
            };
            if let Some((r, c)) = extra_bound {
                state
                    .bounds
                    .entry(r)
                    .and_modify(|cur| *cur = (*cur).min(c))
                    .or_insert(c);
            }
            self.pass_state32(target, &state);
        }
    }

    /// Merge `state` into `edge_states32[target]`. Always inserts on the first jump into
    /// `target` even when `state` is empty (H85), so a later jump with facts cannot override
    /// an earlier path that lacked them.
    fn pass_state32(&mut self, target: u32, state: &EdgeState32) {
        match self.traverse.edge_states32.entry(target) {
            std::collections::hash_map::Entry::Occupied(mut e) => {
                e.get_mut().merge(state);
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(state.clone());
            }
        }
    }

    /// Record an empty incoming state at `target` (e.g. a direct `call` target or `int`
    /// continuation).
    fn pass_empty_state(&mut self, target: u32) {
        if self.is64() {
            self.traverse
                .edge_states
                .entry(target)
                .and_modify(|e| e.merge(&EdgeState::default()))
                .or_default();
        } else if !self.traverse.module.segment_addressed() {
            self.pass_state32(target, &EdgeState32::default());
        }
    }

    /// For a 32-bit conditional branch following `pending_cmp`, return the bounds implied on
    /// `(taken_edge, fallthrough_edge)` (H96).
    fn branch_bounds(
        &self,
        mnemonic: iced_x86::Mnemonic,
    ) -> (
        Option<(iced_x86::Register, usize)>,
        Option<(iced_x86::Register, usize)>,
    ) {
        use iced_x86::Mnemonic::*;
        let Some((reg, limit, scale)) = self.pending_cmp else {
            return (None, None);
        };
        match mnemonic {
            Ja => (None, cmp_bound(limit, scale, true).map(|c| (reg, c))),
            Jae => (None, cmp_bound(limit, scale, false).map(|c| (reg, c))),
            Jbe => (cmp_bound(limit, scale, true).map(|c| (reg, c)), None),
            Jb => (cmp_bound(limit, scale, false).map(|c| (reg, c)), None),
            _ => (None, None),
        }
    }

    /// 32-bit code: track registers known to be scaled by 2 or 4 (for pre-shifted
    /// `shl reg, 2; call/jmp [reg + table]`) and registers loaded from a 4-byte pointer table
    /// (`mov reg, [... + table]; call/jmp reg`).
    fn track32_table(&mut self, instr: &iced_x86::Instruction) {
        use iced_x86::{Mnemonic::*, OpKind, Register};
        let full = |r: Register| r.full_register();
        let reg32 = |n: u32| {
            (instr.op_kind(n) == OpKind::Register)
                .then(|| instr.op_register(n))
                .filter(|r| *r == r.full_register32())
        };
        let imm_u32 = |n: u32| match instr.op_kind(n) {
            OpKind::Immediate8 => Some(instr.immediate8() as u32),
            OpKind::Immediate8to32 => Some(instr.immediate8to32() as u32),
            OpKind::Immediate32 => Some(instr.immediate32()),
            _ => None,
        };

        let mut new_scaled: Option<(Register, u8)> = None;
        let mut new_bound: Option<(Register, IndexBound)> = None;
        let mut new_table_reg: Option<(Register, (u32, Option<IndexBound>))> = None;
        let mut new_cmp: Option<(Register, u32, u8)> = None;

        match instr.mnemonic() {
            Shl | Sal => {
                if let (Some(dst), Some(cnt)) = (reg32(0), imm_u32(1)) {
                    let f = full(dst);
                    let cur = self.scaled.get(&f).copied().unwrap_or(0);
                    let shift = match cnt {
                        1 if cur < 2 => Some(cur + 1),
                        2 if cur == 0 => Some(2),
                        c if c >= 1 => Some(3), // over-scaled (> 4): drop x4 fact (H85)
                        _ => None,
                    };
                    if let Some(s) = shift {
                        new_scaled = Some((f, s));
                        if s <= 2 {
                            new_bound = self.index_bounds.get(&f).copied().map(|c| (f, c));
                        }
                    }
                }
            }
            Add => {
                if let (Some(dst), Some(src)) = (reg32(0), reg32(1))
                    && dst == src
                {
                    let f = full(dst);
                    let cur = self.scaled.get(&f).copied().unwrap_or(0);
                    if cur < 2 {
                        new_scaled = Some((f, cur + 1));
                        new_bound = self.index_bounds.get(&f).copied().map(|c| (f, c));
                    } else {
                        new_scaled = Some((f, 3));
                    }
                }
            }
            Lea => {
                if let Some(dst) = reg32(0)
                    && instr.memory_displacement32() == 0
                {
                    let fd = full(dst);
                    if instr.memory_base() == Register::None
                        && instr.memory_index() != Register::None
                    {
                        let fs = full(instr.memory_index());
                        let cur = self.scaled.get(&fs).copied().unwrap_or(0);
                        match instr.memory_index_scale() {
                            4 if cur == 0 => {
                                new_scaled = Some((fd, 2));
                                new_bound = self.index_bounds.get(&fs).copied().map(|c| (fd, c));
                            }
                            2 if cur < 2 => {
                                new_scaled = Some((fd, cur + 1));
                                new_bound = self.index_bounds.get(&fs).copied().map(|c| (fd, c));
                            }
                            2 | 4 | 8 => {
                                new_scaled = Some((fd, 3));
                            }
                            _ => {}
                        }
                    } else if instr.memory_base() != Register::None
                        && instr.memory_base() == instr.memory_index()
                    {
                        let fs = full(instr.memory_base());
                        let cur = self.scaled.get(&fs).copied().unwrap_or(0);
                        if instr.memory_index_scale() == 1 && cur < 2 {
                            new_scaled = Some((fd, cur + 1));
                            new_bound = self.index_bounds.get(&fs).copied().map(|c| (fd, c));
                        } else {
                            // E.g. `lea eax, [ecx + ecx*4]` (x5) or second doubling: stride > 4.
                            new_scaled = Some((fd, 3));
                        }
                    }
                }
            }
            Imul => {
                let (dst, src, imm) = match instr.op_count() {
                    3 => (reg32(0), reg32(1), imm_u32(2)),
                    2 => (reg32(0), reg32(0), imm_u32(1)),
                    _ => (None, None, None),
                };
                if let (Some(dst), Some(src), Some(imm)) = (dst, src, imm) {
                    let (fd, fs) = (full(dst), full(src));
                    let cur = self.scaled.get(&fs).copied().unwrap_or(0);
                    if imm == 4 && cur == 0 {
                        new_scaled = Some((fd, 2));
                        new_bound = self.index_bounds.get(&fs).copied().map(|c| (fd, c));
                    } else if imm == 2 && cur < 2 {
                        new_scaled = Some((fd, cur + 1));
                        new_bound = self.index_bounds.get(&fs).copied().map(|c| (fd, c));
                    } else if imm > 2 {
                        new_scaled = Some((fd, 3));
                    }
                }
            }
            Mov => {
                if let Some(dst) = reg32(0) {
                    let fd = full(dst);
                    if let Some(src) = reg32(1) {
                        let fs = full(src);
                        if let Some(&s) = self.scaled.get(&fs) {
                            new_scaled = Some((fd, s));
                        }
                        if let Some(&c) = self.index_bounds.get(&fs) {
                            new_bound = Some((fd, c));
                        }
                        if let Some(&t) = self.table_reg.get(&fs) {
                            new_table_reg = Some((fd, t));
                        }
                    } else if instr.op1_kind() == OpKind::Memory && instr.memory_size().size() == 4
                    {
                        let table = instr.memory_displacement32();
                        if table >= 0x1000 {
                            if instr.memory_base() == Register::None
                                && instr.memory_index() != Register::None
                                && instr.memory_index_scale() == 4
                            {
                                let c = self.index_bounds.get(&full(instr.memory_index())).copied();
                                new_table_reg = Some((fd, (table, c)));
                            } else {
                                let reg = match (
                                    instr.memory_base(),
                                    instr.memory_index(),
                                    instr.memory_index_scale(),
                                ) {
                                    (base, Register::None, _) if base != Register::None => {
                                        Some(base)
                                    }
                                    (Register::None, idx, 1) if idx != Register::None => Some(idx),
                                    _ => None,
                                };
                                if let Some(reg) = reg
                                    && self.scaled.get(&full(reg)) == Some(&2)
                                {
                                    let c = self.index_bounds.get(&full(reg)).copied();
                                    new_table_reg = Some((fd, (table, c)));
                                }
                            }
                        }
                    }
                }
            }
            And => {
                if let (Some(dst), Some(mask)) = (reg32(0), imm_u32(1)) {
                    let f = full(dst);
                    match self.scaled.get(&f).copied() {
                        Some(2) => {
                            new_scaled = Some((f, 2));
                            if let Some(c) = ((mask >> 2) as usize).checked_add(1)
                                && c <= 1024
                                && c.is_power_of_two()
                            {
                                new_bound = Some((
                                    f,
                                    IndexBound {
                                        count: c,
                                        origin: BoundOrigin::CrossBlockUnverified,
                                    },
                                ));
                            } else if let Some(&b) = self.index_bounds.get(&f) {
                                new_bound = Some((f, b));
                            }
                        }
                        Some(1) => {
                            new_scaled = Some((f, 1));
                            if let Some(c) = ((mask >> 1) as usize).checked_add(1)
                                && c <= 1024
                                && c.is_power_of_two()
                            {
                                new_bound = Some((
                                    f,
                                    IndexBound {
                                        count: c,
                                        origin: BoundOrigin::CrossBlockUnverified,
                                    },
                                ));
                            } else if let Some(&b) = self.index_bounds.get(&f) {
                                new_bound = Some((f, b));
                            }
                        }
                        Some(s) => {
                            new_scaled = Some((f, s));
                        }
                        None => {
                            if let Some(c) = (mask as usize).checked_add(1)
                                && c <= 1024
                                && c.is_power_of_two()
                            {
                                new_bound = Some((
                                    f,
                                    IndexBound {
                                        count: c,
                                        origin: BoundOrigin::SameBlock,
                                    },
                                ));
                            }
                        }
                    }
                }
            }
            Cmp => {
                if let (Some(dst), Some(limit)) = (reg32(0), imm_u32(1)) {
                    let f = full(dst);
                    let scale = self.scaled.get(&f).copied().unwrap_or(0);
                    if scale <= 2 {
                        new_cmp = Some((f, limit, scale));
                    }
                }
            }
            _ => {}
        }

        let mut factory = iced_x86::InstructionInfoFactory::new();
        let info = factory.info(instr);
        for used in info.used_registers() {
            use iced_x86::OpAccess;
            if matches!(
                used.access(),
                OpAccess::Write
                    | OpAccess::CondWrite
                    | OpAccess::ReadWrite
                    | OpAccess::ReadCondWrite
            ) {
                let r = full(used.register());
                self.scaled.remove(&r);
                self.table_reg.remove(&r);
                self.index_bounds.remove(&r);
                if self.pending_cmp.is_some_and(|(cr, _, _)| cr == r) {
                    self.pending_cmp = None;
                }
            }
        }

        if instr.mnemonic() == Cmp {
            self.pending_cmp = new_cmp;
        } else if instr.rflags_modified() != 0 {
            self.pending_cmp = None;
        }

        if let Some((r, s)) = new_scaled {
            self.scaled.insert(r, s);
        }
        if let Some((r, t)) = new_table_reg {
            self.table_reg.insert(r, t);
        }
        if let Some((r, c)) = new_bound {
            self.index_bounds.insert(r, c);
        }
    }

    /// 64-bit code: update the register facts for one instruction, and recognize switch
    /// dispatch (see TableLoad).
    fn track64(&mut self, instr: &iced_x86::Instruction) {
        use iced_x86::{Mnemonic::*, OpKind, Register};
        let full = |r: Register| r.full_register();
        let reg_op = |n: u32| (instr.op_kind(n) == OpKind::Register).then(|| instr.op_register(n));

        // A table entry load through a register holding a known address.
        let load = match (instr.mnemonic(), reg_op(0)) {
            (Movsxd | Mov, Some(dest))
                if instr.op1_kind() == OpKind::Memory
                    && instr.memory_size().size() == 4
                    && instr.memory_index() != Register::None
                    && instr.memory_index_scale() == 4 =>
            {
                self.state
                    .consts
                    .get(&full(instr.memory_base()))
                    .map(|&base| TableLoad {
                        dest: full(dest),
                        table: base.wrapping_add(instr.memory_displacement64()) as u32,
                        base,
                        count: self.state.bounds.get(&full(instr.memory_index())).copied(),
                        added: false,
                    })
            }
            _ => None,
        };
        // `add dest, base` or `add base, dest` after it: the sum is what is jumped to.
        let sum = match (instr.mnemonic(), self.table_load, reg_op(0), reg_op(1)) {
            (Add, Some(t), Some(d), Some(s)) => {
                let is_base = |r: Register| self.state.consts.get(&full(r)) == Some(&t.base);
                (full(d) == t.dest && is_base(s) || full(s) == t.dest && is_base(d))
                    .then_some(full(d))
            }
            _ => None,
        };
        if let (Some(t), Some(sum)) = (&mut self.table_load, sum) {
            t.added = true;
            t.dest = sum;
        }
        // Keep a register's index bound across a 32-bit zero-extending copy (`mov ecx, ecx`,
        // `mov eax, ecx`), a 64-bit copy (`mov rdx, rcx`), `movsxd rdx, ecx` (bounds are
        // <= 1024 so bit 31 is 0), or `movzx edx, dl` from a bounded 8/16-bit sub-register.
        let copied_bound = match (instr.mnemonic(), reg_op(0), reg_op(1)) {
            (Mov, Some(d), Some(s)) if d.size() >= 4 && s.size() == d.size() => {
                self.state.bounds.get(&full(s)).map(|&c| (full(d), c))
            }
            (Movsxd, Some(d), Some(s)) if d.size() == 8 && s.size() == 4 => {
                self.state.bounds.get(&full(s)).map(|&c| (full(d), c))
            }
            (Movzx, Some(d), Some(s)) if d.size() >= 4 && s.size() <= 2 => {
                self.state.sub_bounds.get(&s).map(|&c| (full(d), c))
            }
            _ => None,
        };
        let copied_const = match (instr.mnemonic(), reg_op(0), reg_op(1)) {
            (Mov, Some(d), Some(s)) if d.size() == 8 && s.size() == 8 => {
                self.state.consts.get(&full(s)).map(|&v| (full(d), v))
            }
            _ => None,
        };

        // Registers written: their facts die (and a pending table load whose register is
        // overwritten by anything else).
        let mut factory = iced_x86::InstructionInfoFactory::new();
        let info = factory.info(instr);
        for used in info.used_registers() {
            use iced_x86::OpAccess;
            if matches!(
                used.access(),
                OpAccess::Write
                    | OpAccess::CondWrite
                    | OpAccess::ReadWrite
                    | OpAccess::ReadCondWrite
            ) {
                let r = full(used.register());
                self.state.kill(r);
                if sum.is_none() && self.table_load.is_some_and(|t| t.dest == r) {
                    self.table_load = None;
                }
            }
        }
        if matches!(
            instr.flow_control(),
            iced_x86::FlowControl::Call | iced_x86::FlowControl::IndirectCall
        ) {
            for r in VOLATILE64 {
                self.state.kill(r);
            }
        }

        if let Some((r, c)) = copied_bound {
            self.state.bounds.insert(r, c);
        }
        if let Some((r, v)) = copied_const {
            self.state.consts.insert(r, v);
        }
        if let Some(l) = load {
            self.table_load = Some(l);
        }
        match (instr.mnemonic(), reg_op(0)) {
            (Lea, Some(dest)) if instr.is_ip_rel_memory_operand() && dest.size() == 8 => {
                let addr = instr.ip_rel_memory_address();
                self.state.consts.insert(full(dest), addr);
                // An address of code taken RIP-relative: a callback, a thread procedure.
                if self.traverse.module.code_memory().contains(&(addr as u32)) {
                    self.traverse.taken.name(addr as u32);
                }
                if self.traverse.module.is_code(addr as u32) {
                    self.traverse.queue.add_candidate(addr as u32);
                }
            }
            (Jmp, Some(target)) => {
                if let Some(t) = self
                    .table_load
                    .filter(|t| t.added && t.dest == full(target))
                {
                    self.found_rel_tables
                        .push((instr.ip32(), t.table, t.base as u32, t.count));
                }
            }
            _ => {}
        }
        if let Some((reg, count)) = is_index_bound(instr) {
            self.state.bounds.insert(reg, count);
        }
        if let Some((reg, count)) = is_sub_index_bound(instr) {
            self.state.sub_bounds.insert(reg, count);
        }
    }

    /// Check the instruction stream for a block of 0 bytes, and bail if so.
    /// A common occurrence when we accidentally start decoding data memory.
    fn check_empty(data: &[u8]) -> anyhow::Result<()> {
        if data.len() > 0x10 && data[..0x10].iter().all(|&b| b == 0) {
            anyhow::bail!("suspicious block of 0");
        }
        Ok(())
    }

    /// Check an instruction for validity, bailing if it is not.
    /// This can happen when decoding randomly invalid data.
    fn check_instr(&self, instr: &iced_x86::Instruction) -> anyhow::Result<()> {
        match instr.mnemonic() {
            iced_x86::Mnemonic::Out => {
                if !self.traverse.module.is_dos() && !self.traverse.module.is_flat_dos() {
                    anyhow::bail!("'out' instruction in non-DOS code");
                }
            }
            iced_x86::Mnemonic::INVALID => anyhow::bail!("invalid instruction"),
            _ => {}
        }
        Ok(())
    }

    /// Scan the immediate parameters to an instruction for values that look like code pointers.
    /// E.g.
    ///   mov eax, somevalue
    /// where somevalue is an address within the code segment.
    /// Very low confidence.
    fn scan_immediates(&mut self, ip: IP, instr: &iced_x86::Instruction) {
        if self.traverse.module.segment_addressed() {
            log::error!("--scan-immediates not supported for segmented (DOS) modules");
            return;
        }

        // A data address a constructor stores (`mov dword [reg], offset vtable`) or an indexed
        // read's base (`call [table+eax*4]`; not a jmp's, a switch): a table of code pointers, maybe
        // (recover_tables).
        if instr.mnemonic() == iced_x86::Mnemonic::Mov
            && instr.op0_kind() == iced_x86::OpKind::Memory
            && instr.op1_kind() == iced_x86::OpKind::Immediate32
            && self.traverse.in_data(instr.immediate32())
        {
            self.traverse.table_refs.push((instr.immediate32(), true));
        }
        if (0..instr.op_count()).any(|n| instr.op_kind(n) == iced_x86::OpKind::Memory)
            && instr.mnemonic() != iced_x86::Mnemonic::Jmp
            && self.traverse.in_data(instr.memory_displacement32())
        {
            let scaled4 = instr.memory_index() != iced_x86::Register::None
                && instr.memory_index_scale() == 4
                && instr.memory_base() == iced_x86::Register::None;
            let preshifted = match (
                instr.memory_base(),
                instr.memory_index(),
                instr.memory_index_scale(),
            ) {
                (base, iced_x86::Register::None, _) if base != iced_x86::Register::None => {
                    self.scaled.get(&base.full_register()) == Some(&2)
                }
                (iced_x86::Register::None, idx, 1) if idx != iced_x86::Register::None => {
                    self.scaled.get(&idx.full_register()) == Some(&2)
                }
                _ => false,
            };
            if scaled4 || preshifted {
                self.traverse
                    .table_refs
                    .push((instr.memory_displacement32(), false));
            }
        }

        for i in 0..instr.op_count() {
            if instr.op_kind(i) == iced_x86::OpKind::Immediate32 {
                let imm = instr.immediate32();
                if self.traverse.module.is_code(imm) {
                    log::info!("{ip} {instr}  ; {imm:x} looks like a code pointer");
                    assert!(!self.traverse.module.segment_addressed());
                    self.traverse.queue.add_candidate(imm);
                    // A code address pushed (a callback argument) or stored by mov may be a
                    // function entry even where other code already runs into it.
                    if matches!(
                        instr.mnemonic(),
                        iced_x86::Mnemonic::Push | iced_x86::Mnemonic::Mov
                    ) {
                        self.traverse.imm_pointers.push(imm);
                    }
                }
            }
        }
    }

    pub fn go(&mut self) -> anyhow::Result<Vec<Instr>> {
        let block_ip = self.block_ip;

        // log::info!("decode block {block_ip}");
        let block_addr = block_ip.to_addr();
        if block_addr >= self.traverse.mem.bytes.len() as u32 {
            anyhow::bail!("ip out of bounds");
        }
        let data = self.traverse.mem.slice_all(block_addr);

        if self.is64() {
            self.state = self
                .traverse
                .edge_states
                .get(&block_addr)
                .cloned()
                .unwrap_or_default();
        } else if !self.traverse.module.segment_addressed()
            && let Some(st) = self.traverse.edge_states32.get(&block_addr)
        {
            self.scaled = st.scaled.clone();
            self.index_bounds = st
                .bounds
                .iter()
                .map(|(&r, &count)| {
                    (
                        r,
                        IndexBound {
                            count,
                            origin: BoundOrigin::Entry(r),
                        },
                    )
                })
                .collect();
        }
        let mut instrs = Vec::new();
        let mut decoder = iced_x86::Decoder::with_ip(
            self.traverse.module.bitness(),
            data,
            block_ip.local() as u64,
            iced_x86::DecoderOptions::NONE,
        );
        while decoder.can_decode() {
            let ip = block_ip.with_local(decoder.ip() as u32);
            if self.traverse.blocks.contains_key(&ip.to_addr()) {
                // Hit a point covered by another block, e.g. a jump target
                self.pass_state(ip.to_addr());
                break;
            }
            if self.traverse.stop_at(ip.to_addr()) {
                // A jump table starts here (tables.rs): the block ends before it, and
                // padding alone is no block.
                if instrs
                    .iter()
                    .all(|i: &Instr| super::tables::is_padding(&i.iced))
                {
                    anyhow::bail!("a jump table starts at {:08x}", ip.to_addr());
                }
                let last = instrs.last().map(|i| i.iced.to_string());
                log::info!(
                    "block {block_ip} ends at jump table {:08x} after {}",
                    ip.to_addr(),
                    last.unwrap_or_default()
                );
                break;
            }
            Self::check_empty(&data[decoder.position()..])?;

            let instr = decoder.decode();
            // log::info!("{ip:08x} {instr}", ip = instr.ip32());

            self.check_instr(&instr)?;

            if self.is64() {
                if let Some((reg, count)) = is_index_bound(&instr) {
                    self.index_bounds.insert(
                        reg,
                        IndexBound {
                            count,
                            origin: BoundOrigin::SameBlock,
                        },
                    );
                }
                self.track64(&instr);
            } else if self.traverse.module.segment_addressed() {
                if let Some((reg, count)) = is_index_bound(&instr) {
                    self.index_bounds.insert(
                        reg,
                        IndexBound {
                            count,
                            origin: BoundOrigin::SameBlock,
                        },
                    );
                }
            }
            if let Some(end) = is_code_lea(&instr, &self.traverse.module.code_memory())
                .filter(|&end| self.traverse.module.is_code(end))
            {
                self.code_leas.push(end);
            }
            if instr.mnemonic() == iced_x86::Mnemonic::Jmp
                && matches!(
                    instr.op0_kind(),
                    iced_x86::OpKind::Register | iced_x86::OpKind::Memory
                )
            {
                self.unrolled.append(&mut self.code_leas);
            }

            instrs.push(Instr {
                ip,
                iced: instr,
                hint: None,
            });
            let new_instr = instrs.last_mut().unwrap();

            if self.traverse.gather.scan_immediates {
                self.scan_immediates(ip, &instr);
            }

            if instr.flow_control() == iced_x86::FlowControl::Next {
                if !self.is64() && !self.traverse.module.segment_addressed() {
                    self.track32_table(&instr);
                }
                continue;
            }

            let ip = block_ip.with_local(instr.ip32());
            use iced_x86::Mnemonic::*;
            match instr.mnemonic() {
                Call | Jmp | Jcxz | Je | Jne | Jb | Js | Jns | Ja | Jae | Jl | Jge | Jecxz
                | Jrcxz | Jg | Jle | Jo | Jno | Jp | Jnp | Jbe | Loop | Loope | Loopne => {
                    self.control_flow(ip, new_instr)?;
                    if instr.mnemonic() == iced_x86::Mnemonic::Call {
                        // Any call (builtin or translated code) may clobber eax/ecx/edx and
                        // flags (H85).
                        for r in VOLATILE32 {
                            self.scaled.remove(&r);
                            self.table_reg.remove(&r);
                            self.index_bounds.remove(&r);
                        }
                        self.pending_cmp = None;
                        if new_instr
                            .hint
                            .as_deref()
                            .is_some_and(|h| !crate::codegen::func::returns_twice(h))
                        {
                            // call was resolved to a builtin function call, don't end block here
                            // (unless the builtin can return again later, like setjmp)
                            continue;
                        }
                    }
                    // A callee that takes its return address never comes back (flat_dos.rs).
                    let gone = instr.code() == iced_x86::Code::Call_rel32_32
                        && self.traverse.takes_return_address(instr.near_branch32());
                    if instr.mnemonic() != Jmp && !gone {
                        // enqueue next instruction as a new block
                        let ip = self.block_ip.with_local(instr.next_ip32());
                        let (_, fallthrough_bound) = self.branch_bounds(instr.mnemonic());
                        self.pass_state_with_bound(ip.to_addr(), fallthrough_bound);
                        self.traverse.queue.enqueue(ip);
                    }
                }
                Ret | Retf | Iret | Iretd | Iretq => {}
                Into => {} // terminates
                Int1 | Int3 | Ud2 => {
                    // 64-bit code has no interpreter; if a handler skips over a trap (Rip +=
                    // len), the instruction after it needs to be discovered unless it is padding.
                    // Skip only `0xcc` and runs of `0x00` (NOT `0x90`: compilers emit `nop`
                    // after `__debugbreak`).
                    if self.traverse.module.bitness() == 64 {
                        let next = instr.next_ip32();
                        let tail = self.traverse.mem.bytes.get(next as usize..).unwrap_or(&[]);
                        let is_pad = tail.is_empty()
                            || tail[0] == 0xcc
                            || tail == [0x00]
                            || tail.starts_with(&[0x00, 0x00]);
                        if !is_pad {
                            if tail[0] == 0x00 {
                                if self.traverse.decodes_like_code(next) {
                                    self.traverse.queue.enqueue(block_ip.with_local(next));
                                }
                            } else {
                                self.traverse.queue.add_candidate(next);
                            }
                        }
                    }
                }
                Int => {
                    let ip = block_ip.with_local(instr.next_ip32());
                    self.pass_empty_state(ip.to_addr());
                    self.traverse.queue.enqueue(ip);
                }
                Syscall | Sysexit | Sysret => anyhow::bail!("syscall not implemented"),
                // Anything else is data decoded as code: end the block; codegen turns the
                // instruction into a runtime panic.
                _ => log::warn!("{ip} unexpected control flow {}", instr),
            }
            break;
        }

        for ft in self.found_tables.iter().copied() {
            // H120: replace any prior record for this dispatch address (including when a split
            // block re-decodes it with no bound) and clear stale completion / length entries.
            self.traverse.clear_jump_dispatch(ft.ip);
            if ft.is_call {
                self.traverse.called_tables.insert(ft.table);
            }
            match ft.bound {
                Some(IndexBound {
                    count,
                    origin: BoundOrigin::SameBlock,
                }) => {
                    let n = self.traverse.scan_jump_table(ft.table, Some(count));
                    log::info!("jump table at {:08x}: {n} entries", ft.table);
                    // H85 + H90: for indirect jumps, only direct `[idx*4 + table]` tables in
                    // read-only sections count as complete jump-target lists (for
                    // regflow/func/kept). Indirect calls still record their table in
                    // `jump_table_of` so callflags + discovery see them.
                    let complete = ft.is_call
                        || (ft.direct_scale4 && self.traverse.is_readonly_range(ft.table, count));
                    if complete {
                        self.traverse.bounded_table_len.insert(
                            ft.ip,
                            super::jump_table::BoundedJump {
                                first: 0,
                                len: count,
                                rel_base: None,
                            },
                        );
                        self.traverse.jump_table_of.insert(ft.ip, ft.table);
                    } else {
                        self.traverse.incomplete_jmp_tables.insert(ft.ip, ft.table);
                    }
                }
                Some(IndexBound { count, origin }) => {
                    // H103 / H119: a bound that arrived from another block never limits the scan
                    // during discovery. Scan unbounded (as `main` does) and defer verifying it
                    // against the final blocks until discovery finishes.
                    let n = self.traverse.scan_jump_table(ft.table, None);
                    log::info!("jump table at {:08x}: {n} entries", ft.table);
                    let entry_reg = match origin {
                        BoundOrigin::Entry(reg) => Some(reg),
                        BoundOrigin::CrossBlockUnverified | BoundOrigin::SameBlock => None,
                    };
                    self.traverse.record_cross_block_bound(
                        block_addr,
                        ft.ip,
                        ft.table,
                        entry_reg,
                        count,
                        ft.is_call,
                        ft.direct_scale4,
                    );
                }
                None => {
                    let n = self.traverse.scan_jump_table(ft.table, None);
                    log::info!("jump table at {:08x}: {n} entries", ft.table);
                    let complete = ft.is_call
                        || (ft.direct_scale4 && self.traverse.is_readonly_table(ft.table));
                    if complete {
                        self.traverse.jump_table_of.insert(ft.ip, ft.table);
                    } else {
                        self.traverse.incomplete_jmp_tables.insert(ft.ip, ft.table);
                    }
                }
            }
        }
        let case_state64 = self.is64().then(|| self.state.consts_only());
        for (jmp, table, base, count) in std::mem::take(&mut self.found_rel_tables) {
            self.traverse.clear_jump_dispatch(jmp);
            let n = self.traverse.scan_rel_jump_table(
                table,
                base,
                count,
                case_state64.as_ref().unwrap(),
            );
            log::info!("jump table at {table:08x} (offsets from {base:08x}): {n} entries");
            let readonly = match count {
                Some(k) => self.traverse.is_readonly_range(table, k),
                None => self.traverse.is_readonly_table(table),
            };
            if readonly {
                if let Some(k) = count {
                    self.traverse.bounded_table_len.insert(
                        jmp,
                        super::jump_table::BoundedJump {
                            first: 0,
                            len: k,
                            rel_base: Some(base),
                        },
                    );
                }
                self.traverse.jump_table_of.insert(jmp, table);
            } else {
                self.traverse.incomplete_jmp_tables.insert(jmp, table);
            }
        }
        for end in std::mem::take(&mut self.unrolled) {
            let n = self.traverse.scan_unrolled_loop(end, case_state64.as_ref());
            log::info!("unrolled loop ending at {end:08x}: {n} entries");
        }

        Ok(instrs)
    }

    /// Given a control flow instruction (e.g. jne or call), enqueue the target of the jump.
    fn control_flow(&mut self, ip: IP, new_instr: &mut Instr) -> anyhow::Result<()> {
        let instr = &new_instr.iced;
        match instr.op0_kind() {
            iced_x86::OpKind::NearBranch16 => {
                let ip = self.block_ip.with_local(instr.near_branch16() as u32);
                self.traverse.queue.enqueue(ip)
            }
            iced_x86::OpKind::NearBranch32 => {
                let target = instr.near_branch32();
                if instr.mnemonic() == iced_x86::Mnemonic::Call {
                    self.pass_empty_state(target);
                } else {
                    let (taken_bound, _) = self.branch_bounds(instr.mnemonic());
                    self.pass_state_with_bound(target, taken_bound);
                }
                let ip = self.block_ip.with_local(target);
                self.traverse.queue.enqueue(ip)
            }
            iced_x86::OpKind::NearBranch64 => {
                // Code lives below 4 GB (see x64/PLAN.md).
                let target = instr.near_branch64() as u32;
                if instr.mnemonic() == iced_x86::Mnemonic::Call {
                    self.pass_empty_state(target);
                } else {
                    self.pass_state(target);
                }
                self.traverse
                    .queue
                    .enqueue(self.block_ip.with_local(target))
            }
            iced_x86::OpKind::FarBranch16 => {
                let ip = IP::Seg((instr.far_branch_selector(), instr.far_branch16()).into());
                self.traverse.queue.enqueue(ip);
            }
            iced_x86::OpKind::Memory => {
                if matches!(
                    instr.mnemonic(),
                    iced_x86::Mnemonic::Call | iced_x86::Mnemonic::Jmp
                ) {
                    // H120 / H157: clear any prior dispatch record at this IP on every decode,
                    // even when a split block no longer recognizes a jump/call table here.
                    self.traverse.clear_jump_dispatch(instr.ip32());
                }
                self.control_flow_indirect(ip, new_instr)?;
            }
            iced_x86::OpKind::Register => {
                if matches!(
                    instr.mnemonic(),
                    iced_x86::Mnemonic::Call | iced_x86::Mnemonic::Jmp
                ) {
                    // H120 / H157: clear stale table/bound records before checking `table_reg`.
                    self.traverse.clear_jump_dispatch(instr.ip32());
                }
                if !self.is64()
                    && !self.traverse.module.segment_addressed()
                    && matches!(
                        instr.mnemonic(),
                        iced_x86::Mnemonic::Call | iced_x86::Mnemonic::Jmp
                    )
                    && let Some(&(table, bound)) =
                        self.table_reg.get(&instr.op0_register().full_register())
                {
                    self.found_tables.push(FoundTable {
                        ip: instr.ip32(),
                        table,
                        bound,
                        is_call: instr.mnemonic() == iced_x86::Mnemonic::Call,
                        direct_scale4: false,
                    });
                }
            }
            d => anyhow::bail!("unhandled jmp {d:?}"),
        }

        Ok(())
    }

    /// Given a control flow instruction to an indirect memory address like
    ///   jne [some expression]
    /// attempt to enqueue the target of the jump.
    fn control_flow_indirect(&mut self, ip: IP, new_instr: &mut Instr) -> anyhow::Result<()> {
        let instr = &new_instr.iced;
        if self.traverse.module.segment_addressed() {
            log::warn!("{ip} {instr}  ; indirect unimplemented");
            return Ok(());
        }

        if let Some(addr) = is_abs_memory_ref(&instr) {
            // `jmp [addr]` for some constant addr
            if let Some(imp) = self.traverse.iat_refs.get(&addr) {
                // `call [foo@IAT]` means `call foo`, the IAT is the pointer to the real function.
                new_instr.hint = Some(format!(
                    "{}::{}{}",
                    imp.dll,
                    imp.func,
                    self.traverse.module.builtin_suffix()
                ));
            } else {
                if addr as usize + 4 > self.traverse.mem.bytes.len() {
                    anyhow::bail!("jmp to invalid address");
                }
                let target = self.traverse.mem.read::<u32>(addr);
                if self.traverse.module.code_memory().contains(&target) {
                    self.traverse.taken.store(addr, target);
                }
                if self.traverse.module.is_code(target) {
                    self.traverse.queue.add_candidate(target);
                }
                log::warn!("{ip} {instr}  ; indirect via memory");
            }
        } else if let Some((table, index)) = is_jump_table_ref(&instr) {
            let bound = self.index_bounds.get(&index.full_register()).copied();
            self.found_tables.push(FoundTable {
                ip: instr.ip32(),
                table,
                bound,
                is_call: instr.mnemonic() == iced_x86::Mnemonic::Call,
                direct_scale4: true,
            });
        } else if !self.is64()
            && let Some((table, reg)) = is_base_table_ref(&instr)
            && self.scaled.get(&reg.full_register()) == Some(&2)
        {
            let bound = self.index_bounds.get(&reg.full_register()).copied();
            self.found_tables.push(FoundTable {
                ip: instr.ip32(),
                table,
                bound,
                is_call: instr.mnemonic() == iced_x86::Mnemonic::Call,
                direct_scale4: false,
            });
        } else {
            log::warn!("{ip} {instr}  ; indirect via memory");
        }
        Ok(())
    }
}

/// Whether final block `instrs` contains `ip` and does not overwrite `entry_reg` (or its
/// direct 32-bit register copy used as the dispatch index) before `ip` (H119).
pub(super) fn block_preserves_index(
    instrs: &[Instr],
    ip: u32,
    entry_reg: iced_x86::Register,
    direct_scale4: bool,
) -> bool {
    use iced_x86::{FlowControl, Mnemonic, OpAccess, OpKind, Register};
    let full = |r: Register| r.full_register();
    let reg32 = |instr: &iced_x86::Instruction, n: u32| {
        (instr.op_kind(n) == OpKind::Register)
            .then(|| instr.op_register(n))
            .filter(|r| *r == r.full_register32())
    };
    let mut aliases: HashSet<Register> = HashSet::from([entry_reg]);
    let mut factory = iced_x86::InstructionInfoFactory::new();
    for item in instrs {
        if item.ip.to_addr() == ip {
            if direct_scale4 {
                return is_jump_table_ref(&item.iced)
                    .is_some_and(|(_, idx)| aliases.contains(&full(idx)));
            }
            return aliases.contains(&entry_reg);
        }
        let instr = &item.iced;
        if instr.mnemonic() == Mnemonic::Mov
            && let (Some(dst), Some(src)) = (reg32(instr, 0), reg32(instr, 1))
        {
            let (fd, fs) = (full(dst), full(src));
            if aliases.contains(&fs) {
                aliases.insert(fd);
            } else {
                aliases.remove(&fd);
            }
            continue;
        }
        let info = factory.info(instr);
        for used in info.used_registers() {
            if matches!(
                used.access(),
                OpAccess::Write
                    | OpAccess::CondWrite
                    | OpAccess::ReadWrite
                    | OpAccess::ReadCondWrite
            ) {
                aliases.remove(&full(used.register()));
            }
        }
        if matches!(
            instr.flow_control(),
            FlowControl::Call | FlowControl::IndirectCall
        ) {
            for r in VOLATILE32 {
                aliases.remove(&r);
            }
        }
    }
    false
}

/// Index bound on `reg` proved by a single final 32-bit predecessor block `instrs` *itself*
/// (starting from an empty incoming state: only `and`, or `cmp` + branch inside `instrs`, with
/// nothing after writing `reg`) on its `taken` or fallthrough (`!taken`) outgoing edge (H119).
pub(super) fn pred_self_edge_bound(
    instrs: &[Instr],
    taken: bool,
    reg: iced_x86::Register,
    direct_scale4: bool,
) -> Option<usize> {
    use iced_x86::{FlowControl, Mnemonic::*, OpAccess, OpKind, Register};
    let last = instrs.last()?;
    let full = |r: Register| r.full_register();
    let reg32 = |instr: &iced_x86::Instruction, n: u32| {
        (instr.op_kind(n) == OpKind::Register)
            .then(|| instr.op_register(n))
            .filter(|r| *r == r.full_register32())
    };
    let imm_u32 = |instr: &iced_x86::Instruction, n: u32| match instr.op_kind(n) {
        OpKind::Immediate8 => Some(instr.immediate8() as u32),
        OpKind::Immediate8to32 => Some(instr.immediate8to32() as u32),
        OpKind::Immediate32 => Some(instr.immediate32()),
        _ => None,
    };

    let mut scaled: HashMap<Register, u8> = HashMap::new();
    let mut bounds: HashMap<Register, usize> = HashMap::new();
    let mut pending_cmp: Option<(Register, u32, u8)> = None;
    let mut factory = iced_x86::InstructionInfoFactory::new();

    let last_is_next = last.iced.flow_control() == FlowControl::Next;
    let body = if last_is_next {
        instrs
    } else {
        &instrs[..instrs.len() - 1]
    };

    for item in body {
        let instr = &item.iced;
        let mut new_scaled: Option<(Register, u8)> = None;
        let mut new_bound: Option<(Register, usize)> = None;
        let mut new_cmp: Option<(Register, u32, u8)> = None;

        match instr.mnemonic() {
            Shl | Sal => {
                if let (Some(dst), Some(cnt)) = (reg32(instr, 0), imm_u32(instr, 1)) {
                    let f = full(dst);
                    let cur = scaled.get(&f).copied().unwrap_or(0);
                    let shift = match cnt {
                        1 if cur < 2 => Some(cur + 1),
                        2 if cur == 0 => Some(2),
                        c if c >= 1 => Some(3),
                        _ => None,
                    };
                    if let Some(s) = shift {
                        new_scaled = Some((f, s));
                        if s <= 2 {
                            new_bound = bounds.get(&f).copied().map(|c| (f, c));
                        }
                    }
                }
            }
            Add => {
                if let (Some(dst), Some(src)) = (reg32(instr, 0), reg32(instr, 1))
                    && dst == src
                {
                    let f = full(dst);
                    let cur = scaled.get(&f).copied().unwrap_or(0);
                    if cur < 2 {
                        new_scaled = Some((f, cur + 1));
                        new_bound = bounds.get(&f).copied().map(|c| (f, c));
                    } else {
                        new_scaled = Some((f, 3));
                    }
                }
            }
            Lea => {
                if let Some(dst) = reg32(instr, 0)
                    && instr.memory_displacement32() == 0
                {
                    let fd = full(dst);
                    if instr.memory_base() == Register::None
                        && instr.memory_index() != Register::None
                    {
                        let fs = full(instr.memory_index());
                        let cur = scaled.get(&fs).copied().unwrap_or(0);
                        match instr.memory_index_scale() {
                            4 if cur == 0 => {
                                new_scaled = Some((fd, 2));
                                new_bound = bounds.get(&fs).copied().map(|c| (fd, c));
                            }
                            2 if cur < 2 => {
                                new_scaled = Some((fd, cur + 1));
                                new_bound = bounds.get(&fs).copied().map(|c| (fd, c));
                            }
                            2 | 4 | 8 => {
                                new_scaled = Some((fd, 3));
                            }
                            _ => {}
                        }
                    } else if instr.memory_base() != Register::None
                        && instr.memory_base() == instr.memory_index()
                    {
                        let fs = full(instr.memory_base());
                        let cur = scaled.get(&fs).copied().unwrap_or(0);
                        if instr.memory_index_scale() == 1 && cur < 2 {
                            new_scaled = Some((fd, cur + 1));
                            new_bound = bounds.get(&fs).copied().map(|c| (fd, c));
                        } else {
                            new_scaled = Some((fd, 3));
                        }
                    }
                }
            }
            Imul => {
                let (dst, src, imm) = match instr.op_count() {
                    3 => (reg32(instr, 0), reg32(instr, 1), imm_u32(instr, 2)),
                    2 => (reg32(instr, 0), reg32(instr, 0), imm_u32(instr, 1)),
                    _ => (None, None, None),
                };
                if let (Some(dst), Some(src), Some(imm)) = (dst, src, imm) {
                    let (fd, fs) = (full(dst), full(src));
                    let cur = scaled.get(&fs).copied().unwrap_or(0);
                    if imm == 4 && cur == 0 {
                        new_scaled = Some((fd, 2));
                        new_bound = bounds.get(&fs).copied().map(|c| (fd, c));
                    } else if imm == 2 && cur < 2 {
                        new_scaled = Some((fd, cur + 1));
                        new_bound = bounds.get(&fs).copied().map(|c| (fd, c));
                    } else if imm > 2 {
                        new_scaled = Some((fd, 3));
                    }
                }
            }
            Mov => {
                if let (Some(dst), Some(src)) = (reg32(instr, 0), reg32(instr, 1)) {
                    let (fd, fs) = (full(dst), full(src));
                    if let Some(&s) = scaled.get(&fs) {
                        new_scaled = Some((fd, s));
                    }
                    if let Some(&c) = bounds.get(&fs) {
                        new_bound = Some((fd, c));
                    }
                }
            }
            And => {
                if let (Some(dst), Some(mask)) = (reg32(instr, 0), imm_u32(instr, 1)) {
                    let f = full(dst);
                    match scaled.get(&f).copied() {
                        Some(s @ (1 | 2)) => {
                            new_scaled = Some((f, s));
                            if let Some(c) = ((mask >> s) as usize).checked_add(1)
                                && c <= 1024
                                && c.is_power_of_two()
                            {
                                new_bound = Some((f, c));
                            } else if let Some(&b) = bounds.get(&f) {
                                new_bound = Some((f, b));
                            }
                        }
                        Some(s) => {
                            new_scaled = Some((f, s));
                        }
                        None => {
                            if let Some(c) = (mask as usize).checked_add(1)
                                && c <= 1024
                                && c.is_power_of_two()
                            {
                                new_bound = Some((f, c));
                            }
                        }
                    }
                }
            }
            Cmp => {
                if let (Some(dst), Some(limit)) = (reg32(instr, 0), imm_u32(instr, 1)) {
                    let f = full(dst);
                    let scale = scaled.get(&f).copied().unwrap_or(0);
                    if scale <= 2 {
                        new_cmp = Some((f, limit, scale));
                    }
                }
            }
            _ => {}
        }

        let info = factory.info(instr);
        for used in info.used_registers() {
            if matches!(
                used.access(),
                OpAccess::Write
                    | OpAccess::CondWrite
                    | OpAccess::ReadWrite
                    | OpAccess::ReadCondWrite
            ) {
                let r = full(used.register());
                scaled.remove(&r);
                bounds.remove(&r);
                if pending_cmp.is_some_and(|(cr, _, _)| cr == r) {
                    pending_cmp = None;
                }
            }
        }
        if matches!(
            instr.flow_control(),
            FlowControl::Call | FlowControl::IndirectCall
        ) {
            for r in VOLATILE32 {
                scaled.remove(&r);
                bounds.remove(&r);
            }
            pending_cmp = None;
        } else if instr.mnemonic() == Cmp {
            pending_cmp = new_cmp;
        } else if instr.rflags_modified() != 0 {
            pending_cmp = None;
        }

        if let Some((r, s)) = new_scaled {
            scaled.insert(r, s);
        }
        if let Some((r, c)) = new_bound {
            bounds.insert(r, c);
        }
    }

    if direct_scale4 && scaled.contains_key(&reg) {
        return None;
    }

    if last_is_next {
        return (!taken).then(|| bounds.get(&reg).copied()).flatten();
    }

    let local = bounds.get(&reg).copied();
    match last.iced.mnemonic() {
        Jmp => taken.then_some(local).flatten(),
        Ja | Jae | Jb | Jbe | Je | Jne | Jg | Jge | Jl | Jle | Jo | Jno | Jp | Jnp | Js | Jns
        | Jcxz | Jecxz | Jrcxz | Loop | Loope | Loopne => {
            let cmp_b = pending_cmp.and_then(|(cr, limit, scale)| {
                if cr != reg {
                    return None;
                }
                match (last.iced.mnemonic(), taken) {
                    (Ja, false) | (Jbe, true) => cmp_bound(limit, scale, true),
                    (Jae, false) | (Jb, true) => cmp_bound(limit, scale, false),
                    _ => None,
                }
            });
            match (local, cmp_b) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::gather::{EntryPoint, Gather, Traverse};
    use crate::{IP, Module, State, WindowsModule};

    fn gather_at(bits: u32, code: &[u8]) -> Vec<u32> {
        const BASE: u32 = 0x40_1000;
        let mut state = State::default();
        state.module = Module::Windows(WindowsModule {
            bits,
            code_memory: BASE..BASE + 0x1000,
            ..Default::default()
        });
        state.mem.reserve(".text".into(), BASE, 0x1000);
        // Fill with 0xcc so trailing uninitialized bytes don't look like code.
        state.mem.write_bytes(BASE, &[0xcc; 0x100]);
        state.mem.write_bytes(BASE, code);
        let gather = Gather {
            entry_points: vec![EntryPoint::Single(IP::Flat(BASE))],
            ..Default::default()
        };
        let mut tr = Traverse::new(&state, &gather);
        tr.discover();
        tr.blocks.keys().copied().collect()
    }

    /// H68: in 64-bit code, after `int3`, `int1`, or `ud2`, discover a following `0x90` (`nop`,
    /// emitted after `__debugbreak`) or single-`0x00` instruction (`add al, al`), while still
    /// skipping `0xcc` padding and runs of `0x00`.
    #[test]
    fn trap_candidate_discovery_64() {
        const BASE: u32 = 0x40_1000;
        // int3; nop; mov eax, 1; ret -> discovers nop block at BASE + 1.
        let blocks = gather_at(64, &[0xcc, 0x90, 0xb8, 1, 0, 0, 0, 0xc3]);
        assert!(blocks.contains(&(BASE + 1)), "int3 + nop: {blocks:x?}");

        // int1; nop; ret -> discovers nop block at BASE + 1.
        let blocks = gather_at(64, &[0xf1, 0x90, 0xc3]);
        assert!(blocks.contains(&(BASE + 1)), "int1 + nop: {blocks:x?}");

        // ud2; nop; ret -> discovers nop block at BASE + 2.
        let blocks = gather_at(64, &[0x0f, 0x0b, 0x90, 0xc3]);
        assert!(blocks.contains(&(BASE + 2)), "ud2 + nop: {blocks:x?}");

        // int3; add al, al (00 c0); ret -> single 0x00 is NOT a run of 0x00, so discovered.
        let blocks = gather_at(64, &[0xcc, 0x00, 0xc0, 0xc3]);
        assert!(blocks.contains(&(BASE + 1)), "int3 + 00 c0: {blocks:x?}");

        // int3; 0xcc 0xcc -> int3 padding skipped.
        let blocks = gather_at(64, &[0xcc, 0xcc, 0xcc]);
        assert!(!blocks.contains(&(BASE + 1)), "int3 + 0xcc: {blocks:x?}");

        // int3; 0x00 0x00 0x00 -> zero-byte padding run skipped.
        let blocks = gather_at(64, &[0xcc, 0x00, 0x00, 0x00]);
        assert!(!blocks.contains(&(BASE + 1)), "int3 + 00 00: {blocks:x?}");

        // 32-bit mode: unchanged (does not enqueue candidate after int3).
        let blocks = gather_at(32, &[0xcc, 0x90, 0xc3]);
        assert!(!blocks.contains(&(BASE + 1)), "32-bit int3: {blocks:x?}");
    }

    /// H405: `OpKind::Immediate8to16` (`cmp dx, -1` = `66 83 FA FF`) must sign-extend to `0xFFFF`
    /// (returning `None`, not a spurious bound of 256 from `immediate16()`).
    #[test]
    fn h405_cmp_dx_neg1_immediate8to16_has_no_bound() {
        let neg1 = iced_x86::Decoder::with_ip(64, &[0x66, 0x83, 0xfa, 0xff], 0x1000, 0).decode();
        assert_eq!(neg1.op1_kind(), iced_x86::OpKind::Immediate8to16);
        assert_eq!(super::is_sub_index_bound(&neg1), None);

        let five = iced_x86::Decoder::with_ip(64, &[0x66, 0x83, 0xfa, 0x05], 0x1000, 0).decode();
        assert_eq!(five.op1_kind(), iced_x86::OpKind::Immediate8to16);
        assert_eq!(
            super::is_sub_index_bound(&five),
            Some((iced_x86::Register::DX, 6))
        );
    }
}
