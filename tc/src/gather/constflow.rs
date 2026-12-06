//! Light constant propagation of code addresses, for indirect call targets that discovery can't
//! see (--scan-immediates). Within each block, forward: which registers, stack slots and
//! struct fields hold a code address loaded as a constant (`mov eax, offset f`, `lea eax, [f]`),
//! through register moves, stores and loads. A code address that reaches a call or jump target
//! (`call eax`, `call [esi+10h]`), is pushed as an argument or is stored to memory is evidence
//! of a function entry (Traverse::promote), and an indirect call or jump whose target is such a
//! constant is resolved (the --report-indirect residual leaves it out).
//!
//! Sound-ish and cheap, not value-set analysis: nothing crosses block boundaries; a write to a
//! register forgets it, a call forgets eax/ecx/edx and every field, and a store through memory
//! that isn't a known slot forgets every field (it may alias); a change of esp forgets the
//! esp-based slots.

use iced_x86::{
    FlowControl, Instruction, InstructionInfoFactory, Mnemonic, OpAccess, OpKind, Register,
};
use std::collections::HashMap;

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
}

fn slot(x: &Instruction) -> Option<Slot> {
    if x.memory_index() != Register::None || x.memory_base() == Register::None {
        return None;
    }
    Some((
        x.memory_base().full_register32(),
        x.memory_displacement32() as i32,
    ))
}

/// Forward over one block's instructions.
pub fn block(
    instrs: &[crate::Instr],
    is_code: &dyn Fn(u32) -> bool,
    info: &mut InstructionInfoFactory,
    flow: &mut Flow,
) {
    let mut regs: HashMap<Register, u32> = HashMap::new();
    let mut mem: HashMap<Slot, u32> = HashMap::new();
    for i in instrs {
        let x = &i.iced;
        let m = x.mnemonic();
        let has_mem = (0..x.op_count()).any(|n| x.op_kind(n) == OpKind::Memory);
        // The value of operand n, if it is a known code address.
        let value =
            |n: u32, regs: &HashMap<Register, u32>, mem: &HashMap<Slot, u32>| match x.op_kind(n) {
                OpKind::Register if x.op_register(n).size() == 4 => {
                    regs.get(&x.op_register(n)).copied()
                }
                OpKind::Immediate32 if is_code(x.immediate32()) => Some(x.immediate32()),
                OpKind::Memory if x.memory_size().size() == 4 => {
                    slot(x).and_then(|s| mem.get(&s).copied())
                }
                _ => None,
            };
        match x.flow_control() {
            FlowControl::IndirectCall | FlowControl::IndirectBranch => {
                if let Some(t) = value(0, &regs, &mem) {
                    flow.evidence.push(t);
                    flow.resolved.insert(i.ip.to_addr(), t);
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
                continue;
            }
            Mnemonic::Lea
                if x.op0_register().size() == 4
                    && x.memory_base() == Register::None
                    && x.memory_index() == Register::None
                    && is_code(x.memory_displacement32()) =>
            {
                regs.insert(x.op0_register(), x.memory_displacement32());
                continue;
            }
            Mnemonic::Mov if x.op0_kind() == OpKind::Memory && x.memory_size().size() == 4 => {
                let v = value(1, &regs, &mem);
                let s = slot(x);
                if let Some(v) = v {
                    // (An immediate stored is scan_immediates's already.)
                    if x.op1_kind() == OpKind::Register {
                        flow.evidence.push(v);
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
                if let Some(v) = value(0, &regs, &mem) {
                    flow.evidence.push(v);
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
            &mut InstructionInfoFactory::new(),
            &mut flow,
        );
        assert_eq!(flow.evidence, [0x401234]);
        assert!(flow.resolved.is_empty());
    }
}
