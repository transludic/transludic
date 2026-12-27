//! Spin-wait and memory-store classification helpers shared by IR lowering and register-flow
//! analysis.

use iced_x86::{InstructionInfoFactory, Mnemonic, OpAccess, OpKind, Register};

pub(super) fn writes(a: OpAccess) -> bool {
    matches!(
        a,
        OpAccess::Write | OpAccess::ReadWrite | OpAccess::CondWrite | OpAccess::ReadCondWrite
    )
}

/// Whether the instruction stores to memory (other than push/call's stack writes).
pub fn stores(x: &iced_x86::Instruction) -> bool {
    if matches!(x.mnemonic(), Mnemonic::Push | Mnemonic::Call) {
        return false;
    }
    InstructionInfoFactory::new()
        .info(x)
        .used_memory()
        .iter()
        .any(|m| writes(m.access()))
}

/// Whether a loop on one block whose body is `body` waits for another thread: it reads memory,
/// stores nothing, calls nothing, and writes no register its memory operands use, so every
/// time round it reads the same places (a flag another thread sets), unlike a scan (`strlen`'s
/// `mov al,[ecx]; inc ecx; test al,al; jne`), which moves on.
pub fn is_spin_wait<'a>(body: impl Iterator<Item = &'a iced_x86::Instruction> + Clone) -> bool {
    let mut info = InstructionInfoFactory::new();
    let mut reads = false;
    let mut addr_regs: Vec<Register> = Vec::new();
    for x in body.clone() {
        if stores(x)
            || matches!(
                x.flow_control(),
                iced_x86::FlowControl::Call | iced_x86::FlowControl::IndirectCall
            )
        {
            return false;
        }
        if (0..x.op_count()).any(|n| x.op_kind(n) == OpKind::Memory) {
            reads = true;
            for r in [x.memory_base(), x.memory_index()] {
                if r != Register::None {
                    addr_regs.push(r.full_register32());
                }
            }
        }
    }
    if !reads {
        return false;
    }
    // Nor x87/SSE state: `fadd [c]; fcom [c]; jcc` (an angle brought into range) reads only
    // constants but computes.
    !body.into_iter().any(|x| {
        info.info(x).used_registers().iter().any(|u| {
            let r = u.register();
            !matches!(u.access(), OpAccess::Read | OpAccess::CondRead)
                && (addr_regs.contains(&r.full_register32()) || r.is_st() || r.is_xmm())
        })
    })
}
