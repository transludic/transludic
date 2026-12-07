//! Light constant propagation of code addresses, for indirect call targets that discovery can't
//! see (--scan-immediates). Within each block, forward: which registers, stack slots and
//! struct fields hold a code address loaded as a constant (`mov eax, offset f`, `lea eax, [f]`),
//! through register moves, stores and loads. A code address that reaches a call or jump target
//! (`call eax`, `call [esi+10h]`), is pushed as an argument or is stored to memory is evidence
//! of a function entry (Traverse::promote), and an indirect call or jump whose target is such a
//! constant is resolved (the --report-indirect residual leaves it out), as is one through an
//! import's address loaded from its IAT slot (`mov esi, [IAT]; call esi`).
//!
//! Sound-ish and cheap, not value-set analysis: a block starts from what all its predecessors
//! agree on, if they have all been seen (blocks go in address order, so a loop head reached by
//! its back edge starts empty: `flows`); a write to a register forgets it, a call forgets
//! eax/ecx/edx and every field, and a store through memory that isn't a known slot forgets
//! every field (it may alias); a change of esp forgets the esp-based slots.

use iced_x86::{
    FlowControl, Instruction, InstructionInfoFactory, Mnemonic, OpAccess, OpKind, Register,
};
use std::collections::{HashMap, HashSet};

/// A memory location: base register and displacement, no index (stack slots are those based on
/// esp/ebp).
type Slot = (Register, i32);

/// What constflow found.
#[derive(Default)]
pub struct Flow {
    /// Code addresses passed, stored or called (each once).
    pub evidence: Vec<u32>,
    /// Indirect call/jump address -> the code address it reaches.
    pub resolved: HashMap<u32, u32>,
    /// Indirect calls/jumps through a register or memory holding an import's address, loaded
    /// from its IAT slot.
    pub imports: HashSet<u32>,
}

/// A value that is an import's IAT slot rather than a code address.
const IMPORT: u64 = 1 << 32;

fn slot(x: &Instruction) -> Option<Slot> {
    if x.memory_index() != Register::None || x.memory_base() == Register::None {
        return None;
    }
    Some((
        x.memory_base().full_register32(),
        x.memory_displacement32() as i32,
    ))
}

/// What is known at a point: registers and memory slots holding a code address, or IMPORT |
/// an import's IAT slot (`mov esi, [IAT]; call esi`).
#[derive(Clone, Default, PartialEq)]
pub struct Known {
    regs: HashMap<Register, u64>,
    mem: HashMap<Slot, u64>,
}

impl Known {
    /// What both know.
    pub fn meet(&mut self, other: &Known) {
        self.regs.retain(|r, v| other.regs.get(r) == Some(v));
        self.mem.retain(|s, v| other.mem.get(s) == Some(v));
    }
}

/// Every block, in address order, each starting from what all its predecessors (fallthrough and
/// direct branches) agree on when all of them came before it, else from nothing.
/// Blocks reached otherwise (call targets, switch targets in `entries`) start from nothing.
pub fn flows(
    blocks: &std::collections::BTreeMap<u32, crate::Block>,
    entries: &HashSet<u32>,
    is_code: &dyn Fn(u32) -> bool,
    is_iat: &dyn Fn(u32) -> bool,
) -> Flow {
    use crate::BlockType;
    let mut preds: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut entries = entries.clone();
    for (&addr, b) in blocks {
        let BlockType::Instrs(instrs) = &b.ty else {
            continue;
        };
        let last = &instrs.last().unwrap().iced;
        let mut succ = Vec::new();
        match last.flow_control() {
            FlowControl::UnconditionalBranch => succ.push(last.near_branch_target() as u32),
            FlowControl::ConditionalBranch => {
                succ.push(last.near_branch_target() as u32);
                succ.push(last.next_ip32());
            }
            FlowControl::Return | FlowControl::IndirectBranch | FlowControl::Interrupt => {}
            _ => succ.push(last.next_ip32()),
        }
        for t in succ {
            preds.entry(t).or_default().push(addr);
        }
        for i in instrs {
            if i.iced.flow_control() == FlowControl::Call {
                entries.insert(i.iced.near_branch_target() as u32);
            }
        }
    }
    let mut flow = Flow::default();
    let mut out: HashMap<u32, Known> = HashMap::new();
    let mut info = InstructionInfoFactory::new();
    for (&addr, b) in blocks {
        let BlockType::Instrs(instrs) = &b.ty else {
            continue;
        };
        let start = match preds.get(&addr) {
            Some(ps) if !entries.contains(&addr) && ps.iter().all(|p| out.contains_key(p)) => {
                let mut k = out[&ps[0]].clone();
                for p in &ps[1..] {
                    k.meet(&out[p]);
                }
                k
            }
            _ => Known::default(),
        };
        let k = block_from(instrs, start, is_code, is_iat, &mut info, &mut flow);
        out.insert(addr, k);
    }
    flow
}

/// Forward over one block's instructions, from nothing known (the tests').
#[cfg(test)]
pub fn block(
    instrs: &[crate::Instr],
    is_code: &dyn Fn(u32) -> bool,
    is_iat: &dyn Fn(u32) -> bool,
    info: &mut InstructionInfoFactory,
    flow: &mut Flow,
) {
    block_from(instrs, Known::default(), is_code, is_iat, info, flow);
}

/// `reg` was written: the slots based on it are other places now.
fn forget_base(mem: &mut HashMap<Slot, u64>, reg: Register) {
    let full = reg.full_register32();
    mem.retain(|s, _| s.0 != full);
}

/// Forward over one block's instructions from `known`; what is known at its end.
fn block_from(
    instrs: &[crate::Instr],
    known: Known,
    is_code: &dyn Fn(u32) -> bool,
    is_iat: &dyn Fn(u32) -> bool,
    info: &mut InstructionInfoFactory,
    flow: &mut Flow,
) -> Known {
    let Known { mut regs, mut mem } = known;
    for i in instrs {
        let x = &i.iced;
        let m = x.mnemonic();
        let has_mem = (0..x.op_count()).any(|n| x.op_kind(n) == OpKind::Memory);
        // The value of operand n, if it is a known code address.
        let value =
            |n: u32, regs: &HashMap<Register, u64>, mem: &HashMap<Slot, u64>| match x.op_kind(n) {
                OpKind::Register if x.op_register(n).size() == 4 => {
                    regs.get(&x.op_register(n)).copied()
                }
                OpKind::Immediate32 if is_code(x.immediate32()) => Some(x.immediate32() as u64),
                OpKind::Memory
                    if x.memory_size().size() == 4
                        && x.memory_base() == Register::None
                        && x.memory_index() == Register::None
                        && is_iat(x.memory_displacement32()) =>
                {
                    Some(IMPORT | x.memory_displacement32() as u64)
                }
                OpKind::Memory if x.memory_size().size() == 4 => {
                    slot(x).and_then(|s| mem.get(&s).copied())
                }
                _ => None,
            };
        match x.flow_control() {
            FlowControl::IndirectCall | FlowControl::IndirectBranch => {
                match value(0, &regs, &mem) {
                    // `call [IAT]` itself is discovery's already.
                    Some(t) if t & IMPORT != 0 => {
                        if x.op0_kind() != OpKind::Memory || x.memory_base() != Register::None {
                            flow.imports.insert(i.ip.to_addr());
                        }
                    }
                    Some(t) => {
                        flow.evidence.push(t as u32);
                        flow.resolved.insert(i.ip.to_addr(), t as u32);
                    }
                    None => {}
                }
            }
            _ => {}
        }
        match m {
            Mnemonic::Mov if x.op0_kind() == OpKind::Register && x.op0_register().size() == 4 => {
                let v = value(1, &regs, &mem);
                match v {
                    Some(v) => regs.insert(x.op0_register(), v),
                    None => regs.remove(&x.op0_register()),
                };
                // Slots based on the register are other places now.
                forget_base(&mut mem, x.op0_register());
                continue;
            }
            Mnemonic::Lea
                if x.op0_register().size() == 4
                    && x.memory_base() == Register::None
                    && x.memory_index() == Register::None
                    && is_code(x.memory_displacement32()) =>
            {
                regs.insert(x.op0_register(), x.memory_displacement32() as u64);
                forget_base(&mut mem, x.op0_register());
                continue;
            }
            Mnemonic::Mov if x.op0_kind() == OpKind::Memory && x.memory_size().size() == 4 => {
                let v = value(1, &regs, &mem);
                let s = slot(x);
                if let Some(v) = v.filter(|v| v & IMPORT == 0) {
                    // (An immediate stored is scan_immediates's already.)
                    if x.op1_kind() == OpKind::Register {
                        flow.evidence.push(v as u32);
                    }
                }
                match (s, v) {
                    (Some(s), Some(v)) => {
                        mem.insert(s, v);
                    }
                    (Some(s), None) => {
                        mem.remove(&s);
                    }
                    // An indexed store may alias any field.
                    (None, _) => mem.clear(),
                }
                continue;
            }
            Mnemonic::Push if x.op0_kind() != OpKind::Immediate32 => {
                if let Some(v) = value(0, &regs, &mem).filter(|v| v & IMPORT == 0) {
                    flow.evidence.push(v as u32);
                }
            }
            _ => {}
        }
        if matches!(
            x.flow_control(),
            FlowControl::Call | FlowControl::IndirectCall
        ) {
            for r in [Register::EAX, Register::ECX, Register::EDX] {
                regs.remove(&r);
            }
            mem.clear();
            continue;
        }
        // Anything else: forget what it writes.
        for u in info.info(x).used_registers() {
            if matches!(
                u.access(),
                OpAccess::Write
                    | OpAccess::CondWrite
                    | OpAccess::ReadWrite
                    | OpAccess::ReadCondWrite
            ) {
                let full = u.register().full_register32();
                regs.remove(&full);
                if full == Register::ESP {
                    mem.retain(|s, _| s.0 != Register::ESP);
                }
                // Slots based on a register that changed are other places now.
                mem.retain(|s, _| s.0 != full);
            }
        }
        if has_mem
            && info.info(x).used_memory().iter().any(|u| {
                matches!(
                    u.access(),
                    OpAccess::Write
                        | OpAccess::ReadWrite
                        | OpAccess::CondWrite
                        | OpAccess::ReadCondWrite
                )
            })
        {
            match slot(x) {
                Some(s) => {
                    mem.remove(&s);
                }
                None => mem.clear(),
            }
        }
    }
    Known { regs, mem }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instrs(code: &[u8]) -> Vec<crate::Instr> {
        let mut d = iced_x86::Decoder::with_ip(32, code, 0x1000, iced_x86::DecoderOptions::NONE);
        let mut v = Vec::new();
        while d.can_decode() {
            let iced = d.decode();
            v.push(crate::Instr {
                ip: crate::IP::Flat(iced.ip32()),
                iced,
                hint: None,
            });
        }
        v
    }

    #[test]
    fn code_address_through_a_field() {
        // mov eax, 401000h; mov [esi+10h], eax; call [esi+10h]
        let code = [
            0xb8, 0x00, 0x10, 0x40, 0x00, 0x89, 0x46, 0x10, 0xff, 0x56, 0x10,
        ];
        let mut flow = Flow::default();
        let is_code = |a: u32| (0x400000..0x500000).contains(&a);
        block(
            &instrs(&code),
            &is_code,
            &|_| false,
            &mut InstructionInfoFactory::new(),
            &mut flow,
        );
        assert_eq!(flow.resolved.get(&0x1008), Some(&0x401000));
        assert!(flow.evidence.contains(&0x401000));
    }

    #[test]
    fn writes_forget() {
        // mov eax, 401000h; add esi, 4 (the slot's base changes); mov [esi+10h], eax;
        // inc eax; call eax
        let code = [
            0xb8, 0x00, 0x10, 0x40, 0x00, 0x83, 0xc6, 0x04, 0x89, 0x46, 0x10, 0x40, 0xff, 0xd0,
        ];
        let mut flow = Flow::default();
        let is_code = |a: u32| (0x400000..0x500000).contains(&a);
        block(
            &instrs(&code),
            &is_code,
            &|_| false,
            &mut InstructionInfoFactory::new(),
            &mut flow,
        );
        assert!(flow.resolved.is_empty());
        // The store of eax is still evidence.
        assert_eq!(flow.evidence, [0x401000]);
    }

    #[test]
    fn pushed_register_and_lea() {
        // lea ecx, [401234h]; push ecx; call [esp] (a stack slot isn't tracked across the push's
        // esp change)
        let code = [0x8d, 0x0d, 0x34, 0x12, 0x40, 0x00, 0x51, 0xff, 0x14, 0x24];
        let mut flow = Flow::default();
        let is_code = |a: u32| (0x400000..0x500000).contains(&a);
        block(
            &instrs(&code),
            &is_code,
            &|_| false,
            &mut InstructionInfoFactory::new(),
            &mut flow,
        );
        assert_eq!(flow.evidence, [0x401234]);
        assert!(flow.resolved.is_empty());
    }

    #[test]
    fn base_register_moved_or_lea_forgets_slots() {
        let is_code = |a: u32| (0x400000..0x500000).contains(&a);
        // mov eax, 401000h; mov [esi+10h], eax; mov esi, edi; call [esi+10h]
        // mov eax, 401000h; mov [esi+10h], eax; lea esi, [402000h]; call [esi+10h]
        let codes: [&[u8]; 2] = [
            &[
                0xb8, 0x00, 0x10, 0x40, 0x00, 0x89, 0x46, 0x10, 0x89, 0xfe, 0xff, 0x56, 0x10,
            ],
            &[
                0xb8, 0x00, 0x10, 0x40, 0x00, 0x89, 0x46, 0x10, 0x8d, 0x35, 0x00, 0x20, 0x40, 0x00,
                0xff, 0x56, 0x10,
            ],
        ];
        for code in codes {
            let mut flow = Flow::default();
            block(
                &instrs(code),
                &is_code,
                &|_| false,
                &mut InstructionInfoFactory::new(),
                &mut flow,
            );
            assert!(
                flow.resolved.is_empty(),
                "{code:02x?}: {:x?}",
                flow.resolved
            );
        }
    }

    #[test]
    fn import_through_a_register() {
        // mov esi, [500000h]; push 0; call esi
        let code = [0x8b, 0x35, 0x00, 0x00, 0x50, 0x00, 0x6a, 0x00, 0xff, 0xd6];
        let mut flow = Flow::default();
        let is_code = |a: u32| (0x400000..0x500000).contains(&a);
        let is_iat = |a: u32| a == 0x500000;
        block(
            &instrs(&code),
            &is_code,
            &is_iat,
            &mut InstructionInfoFactory::new(),
            &mut flow,
        );
        assert!(flow.imports.contains(&0x1008));
        assert!(flow.evidence.is_empty() && flow.resolved.is_empty());
    }
}
