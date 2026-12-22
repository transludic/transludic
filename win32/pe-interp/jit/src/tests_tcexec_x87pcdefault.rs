//! tc IR mode's precision control default (deusex-web issue 2463, user 2026-12-21: PC = 24 is
//! opt-in, THESEUS_X87_PC=1). Rust mode's x87_add .. x87_sqrt test `x87_cw_plain`, which ORs
//! the runtime's force (fpu_pc.rs PC_FORCE: 0x200 by default, 0 with PC = 24 on) into the
//! control word before reading PC; the IR's inline test (llvm.rs x87_pc) reads the same force at
//! run time (`@tcir_x87_pc_force`, the runtime's export of it). So by default a PC = 24 control
//! word with RC nearest stays on the inline f64 path, with no call to the helper (`tcir_x87`),
//! and with PC = 24 on it takes the helper's 24-bit result. One compiled function, run under
//! both forces: the force is read at run time, not baked in when the function is compiled.
//! Expected values from the host x87 (x87oracle fdiv, as runtime/tests/x87_pc_default.rs).

use std::collections::BTreeSet;

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, EXTERNS, STACK, assemble, blocks_of, load, stubs};
use crate::{front, ir, llvm};

/// 1/3 under PC = 24, RC nearest (x87oracle fdiv 07f 3ff0000000000000 4008000000000000:
/// m64=3fd5555560000000).
const THIRD_PC24: u64 = 0x3fd5_5555_6000_0000;
/// 1/3 at 53 bits, RC nearest (x87oracle fdiv 27f: m64=3fd5555555555555).
const THIRD_53: u64 = 0x3fd5_5555_5555_5555;

#[test]
fn tc_x87_pc_default() {
    // The helper's PC = 24 result needs the runtime's own force off (process-wide; the jit tests
    // only ever turn PC = 24 on). The compiled code's force is the stubs' copy, set per run.
    runtime::set_x87_pc(true);
    let _serial = crate::tests_exec::serial();
    let (name, body) = case("fldcw 0x007f; fld1; fdiv m64 3.0; fstp m64", |a| {
        a.mov(word_ptr(edi + 0x60), 0x007fu32)?;
        a.fldcw(word_ptr(edi + 0x60))?;
        a.fld1()?;
        a.fdiv(qword_ptr(esi))?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let b = assemble(&body, CODE, &name);
    for (o, x) in b.iter().enumerate() {
        ctx.memory.write::<u8>(CODE + o as u32, *x);
    }
    let blocks = blocks_of(&b, CODE, &[]);
    let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let formed = front::tcfn::form(CODE, &refs).unwrap_or_else(|e| panic!("not formed: {e:?}"));
    let (r, st) = front::tcfn::lower(&formed);
    assert_eq!(st.fallbacks, 0, "falls back");
    ir::verify(&r).unwrap_or_else(|e| panic!("{e}"));
    let ll = llvm::module_tc(&[&r], &|_| None);
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_x87_pc_default", &[CODE]) else {
        return;
    };
    let x87 = EXTERNS
        .iter()
        .position(|(n, ..)| *n == "tcir_x87")
        .expect("tcir_x87 stub");
    for (force, want, want_calls) in [
        // The default: PC = 24 ignored, the inline f64 divide, no helper call.
        (0x200u16, THIRD_53, 0u32),
        // THESEUS_X87_PC=1: the helper (runtime x87_div), 24 bits.
        (0, THIRD_PC24, 1),
        // The default again, after it: the same compiled code.
        (0x200, THIRD_53, 0),
    ] {
        ctx.cpu = CPU::default();
        ctx.cpu.fpu.control = 0x037f;
        let r = &mut ctx.cpu.regs;
        (r.esi, r.edi, r.esp) = (DATA, DATA + 0x100, STACK);
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.memory.write::<u64>(DATA, 3.0f64.to_bits());
        ctx.memory.write::<u64>(DATA + 0x100, 0);
        let counter = m.calls[x87];
        unsafe {
            *m.pc_force = force;
            *counter = 0;
        }
        let mem = ctx.memory.base_ptr();
        let stp = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        };
        let x = unsafe { (m.fns[0])(stp, mem, CODE) };
        assert_eq!(
            ((x >> 32) as u32, x as u32),
            (ir::EXIT_RET, DONE),
            "force {force:#x}: the exit"
        );
        let got = ctx.memory.read::<u64>(DATA + 0x100);
        assert_eq!(
            got, want,
            "force {force:#x}: 1/3 under fldcw 0x007f: {got:#018x}, want {want:#018x}"
        );
        assert_eq!(unsafe { *counter }, want_calls, "force {force:#x}: tcir_x87 calls");
    }
}
