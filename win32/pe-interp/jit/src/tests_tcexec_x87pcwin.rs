//! tc IR mode's precision control default (deusex-web issue 2463: PC = 24 is opt-in,
//! THESEUS_X87_PC=1) on the directed-rounding windows
//! (llvm_x87.rs `directed_window`, 24-bit and 53-bit copies for RC up or chop) and the
//! helper's PC = 24 short cut (runtime tcir.rs `tcir_x87`). Both read PC with the runtime's force
//! ORed in, so by default a guest that sets PC = 24 gets 53-bit results, and with PC = 24 on it
//! gets 24-bit ones. One compiled function per lowering (windows and exact per-op), run under
//! both forces: the force is read at run time.
//!
//! The runtime's own force is on (PC = 24) in this process, as in every jit test. For the default
//! runs the stubs' `tcir_x87` is pointed at the helper as it runs by default (`x87_default`: the
//! force 0x200 ORed into its control word, as fpu_pc.rs x87_cw_plain and round_cw do); the
//! helper's own read of the force is tested in runtime/tests/x87_pc_helper.rs.
//!
//! Expected values (IEEE 754 directed rounding at the precision PC selects, Intel SDM vol. 1
//! 8.1.5.2 and 4.8.4): 1 - 2^-60 chopped is 1 - 2^-53 at 53 bits, 1 - 2^-24 at 24 bits;
//! 1 + 2^-60 rounded up is 1 + 2^-52 at 53 bits, 1 + 2^-23 at 24 bits. The window's other
//! operations (1 * 1, 0 * 0 and the sum with 0) are exact.

use std::collections::BTreeSet;

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, EXTERNS, STACK, assemble, blocks_of, load, stubs};
use crate::{front, ir, llvm};

/// The runtime's x87 helper as it runs by default (PC force 0x200).
extern "C" fn x87_default(op: u32, cw: u32, a: f64, b: f64) -> f64 {
    runtime::tcir::tcir_x87(op, cw | 0x200, a, b)
}

#[test]
fn tc_x87_pc_directed_default() {
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = crate::tests_exec::serial();
    // tests_tcexec_x87win's tc_x87_window_chop shape (a directed window: single inputs, three
    // operations, the window ending at fnstsw), as 1 * 1 - sub + 0 * 0.
    let (name, body) = case(
        "PC = 24 directed: fld m32; fmul m32; fsub m32; fld m32; fmul m32; faddp; fst m32; fcom m32; fnstsw; fstp m64",
        |a| {
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fsub(dword_ptr(esi + 8))?;
            a.fld(dword_ptr(esi + 12))?;
            a.fmul(dword_ptr(esi + 16))?;
            a.faddp(st1, st0)?;
            a.fst(dword_ptr(edi + 16))?;
            a.fcom(dword_ptr(esi + 20))?;
            a.fnstsw(ax)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        },
    );
    // (control word, the subtrahend, the 53-bit result, the 24-bit result.)
    let cases = [
        (
            0x0c7fu16,
            2f32.powi(-60),
            0x3fef_ffff_ffff_ffffu64,
            0x3fef_ffff_e000_0000u64,
        ),
        (
            0x087f,
            -2f32.powi(-60),
            0x3ff0_0000_0000_0001,
            0x3ff0_0000_2000_0000,
        ),
    ];
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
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
    let x87 = EXTERNS
        .iter()
        .position(|(n, ..)| *n == "tcir_x87")
        .expect("tcir_x87 stub");
    for exact in [false, true] {
        let ll = llvm::module_tc_x87(&[&r], &|_| None, exact);
        assert_eq!(
            ll.contains("%directed = or i1 %ceil, %chop"),
            !exact,
            "exact {exact}: the directed window\n{ll}"
        );
        crate::tests_tcexec_x87pcdefault::pc_tests(&ll);
        let Some(m) = load(
            &ll,
            &stubs(&BTreeSet::new()),
            "tc_x87_pc_directed_default",
            &[CODE],
        ) else {
            return;
        };
        let slot = m.ptrs[x87];
        let helper = unsafe { *slot };
        for (cw, sub, want53, want24) in cases {
            // The default, PC = 24 on, the default again: the same compiled code.
            for (force, want) in [(0x200u16, want53), (0, want24), (0x200, want53)] {
                let what = format!("exact {exact}, cw {cw:#06x}, force {force:#x}");
                unsafe {
                    *m.pc_force = force;
                    *slot = if force == 0 {
                        helper
                    } else {
                        x87_default as *const () as usize
                    };
                }
                ctx.cpu = CPU::default();
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = cw;
                let r = &mut ctx.cpu.regs;
                (r.esi, r.edi, r.esp) = (DATA, DATA + 0x100, STACK);
                ctx.memory.write::<u32>(STACK, DONE);
                for (i, v) in [1.0f32, 1.0, sub, 0.0, 0.0, 0.0].into_iter().enumerate() {
                    ctx.memory.write::<f32>(DATA + 4 * i as u32, v);
                }
                ctx.memory.write::<u64>(DATA + 0x100, 0);
                let mem = ctx.memory.base_ptr();
                let stp = unsafe {
                    (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
                };
                let calls = unsafe { *m.calls[x87] };
                let x = unsafe { (m.fns[0])(stp, mem, CODE) };
                assert_eq!(
                    unsafe { *m.calls[x87] } != calls,
                    exact,
                    "{what}: helper calls"
                );
                assert_eq!(
                    ((x >> 32) as u32, x as u32),
                    (ir::EXIT_RET, DONE),
                    "{what}: the exit"
                );
                let got = ctx.memory.read::<u64>(DATA + 0x100);
                assert_eq!(got, want, "{what}: {got:#018x}, want {want:#018x}");
            }
        }
        unsafe { *slot = helper };
    }
}
