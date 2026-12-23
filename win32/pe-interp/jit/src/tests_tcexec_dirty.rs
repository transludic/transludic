//! tc writes back at a call or exit only the registers that may differ from the CPU's
//! (llvm.rs `dirty_params`: those an edge changed), except after a block that wrote the CPU's
//! registers itself (a helper's state commit, a param StoreState, a fallback, Op::Ext, a divide
//! error): then every one (deusex-web issue 2806). `xchg eax, ebx` is a renaming in front.rs (no
//! op), so after `xchg eax, ebx; rep stosd; xchg eax, ebx` eax and ebx are the block's own
//! parameters again, though rep stos's state commit (Op::RepStr) left them swapped in the CPU:
//! only the whole-block rule writes them back. In one block, and with the swap ending in another
//! block than the commit. Run whole against the interpreter (tests_tcexec_fns' harness).

use iced_x86::code_asm::*;

use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{check, fun};

fn b(f: impl Fn(&mut CodeAssembler) -> Result<(), iced_x86::IcedError> + 'static) -> Asm {
    Box::new(f)
}

#[test]
fn tc_dirty_after_helper() {
    let one = b(|a| {
        a.xchg(eax, ebx)?;
        a.rep().stosd()?;
        a.xchg(eax, ebx)?;
        a.ret()
    });
    let two = b(|a| {
        let mut next = a.create_label();
        a.xchg(eax, ebx)?;
        a.rep().stosd()?;
        a.jmp(next)?;
        a.set_label(&mut next)?;
        a.xchg(eax, ebx)?;
        a.add(edx, 1)?;
        a.ret()
    });
    let three = b(|a| {
        let mut next = a.create_label();
        a.xchg(eax, ebx)?;
        a.rep().stosd()?;
        a.xchg(eax, ebx)?;
        a.jmp(next)?;
        a.set_label(&mut next)?;
        a.add(edx, 1)?;
        a.ret()
    });
    check(
        "tc_dirty_after_helper",
        vec![
            fun("xchg; rep stosd; xchg; ret", one, vec![]),
            fun("xchg; rep stosd | xchg; ret", two, vec![]),
            fun("xchg; rep stosd; xchg | ret", three, vec![]),
        ],
        16,
    );
}
