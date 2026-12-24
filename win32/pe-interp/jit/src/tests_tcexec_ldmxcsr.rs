//! ldmxcsr in tc IR mode reaches the runtime (`tcir_ldmxcsr`, runtime fpu.rs `ldmxcsr`), which
//! reports a mode MXCSR asks for that isn't modelled (rounding other than nearest, unmasked
//! exceptions, FZ/DAZ). Dropping the op loses that report silently, and the result registers
//! can't show it (MXCSR isn't modelled), so the test counts the calls through the stubs
//! (`Loaded::calls`): one per ldmxcsr executed, in straight-line code and in a loop.

use std::collections::BTreeSet;

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, EXTERNS, STACK, assemble, blocks_of, load, stubs};
use crate::{front, ir, llvm};

#[test]
fn tc_native_ldmxcsr_reported() {
    let _serial = crate::tests_exec::serial();
    // (case, how many ldmxcsr it executes.)
    let cases = [
        (
            case(
                "ldmxcsr of round-toward-zero, then of the reset value",
                |a| {
                    a.mov(dword_ptr(edi + 0x30), 0x7f80u32)?;
                    a.ldmxcsr(dword_ptr(edi + 0x30))?;
                    a.mov(dword_ptr(edi + 0x30), 0x1f80u32)?;
                    a.ldmxcsr(dword_ptr(edi + 0x30))?;
                    a.ret()
                },
            ),
            2u32,
        ),
        (
            case("3x ldmxcsr in a loop", |a| {
                let mut top = a.create_label();
                a.mov(ecx, 3)?;
                a.mov(dword_ptr(edi + 0x30), 0x1f80u32)?;
                a.set_label(&mut top)?;
                a.ldmxcsr(dword_ptr(edi + 0x30))?;
                a.dec(ecx)?;
                a.jnz(top)?;
                a.ret()
            }),
            3,
        ),
    ];
    let at = EXTERNS
        .iter()
        .position(|(n, ..)| *n == "tcir_ldmxcsr")
        .expect("tcir_ldmxcsr stub");
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for ((name, body), want) in cases {
        let b = assemble(&body, CODE, &name);
        for (o, x) in b.iter().enumerate() {
            ctx.memory.write::<u8>(CODE + o as u32, *x);
        }
        let blocks = blocks_of(&b, CODE, &[]);
        let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed =
            front::tcfn::form(CODE, &refs).unwrap_or_else(|e| panic!("{name}: not formed: {e:?}"));
        let (r, st) = front::tcfn::lower(&formed);
        assert_eq!(st.fallbacks, 0, "{name}: falls back");
        ir::verify(&r).unwrap_or_else(|e| panic!("{name}: {e}"));
        let ll = llvm::module_tc(&[&r], &|_| None);
        let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_native_ldmxcsr", &[CODE]) else {
            return;
        };
        ctx.cpu = CPU::default();
        let r = &mut ctx.cpu.regs;
        (r.esi, r.edi, r.esp) = (DATA, DATA + 0x100, STACK);
        ctx.memory.write::<u32>(STACK, DONE);
        let counter = m.calls[at];
        unsafe { *counter = 0 };
        let mem = ctx.memory.base_ptr();
        let stp = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        };
        let x = unsafe { (m.fns[0])(stp, mem, CODE) };
        assert_eq!(
            ((x >> 32) as u32, x as u32),
            (ir::EXIT_RET, DONE),
            "{name}: the exit"
        );
        assert_eq!(unsafe { *counter }, want, "{name}: tcir_ldmxcsr calls");
    }
}
