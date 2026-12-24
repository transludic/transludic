//! The fixed entry selects one of two directed copies using the guest control
//! word and the runtime PC force. Run the same compiled function with both
//! settings and check that ordinary 53-bit operations avoid tcir_x87.
//!
//! The runtime's own force is on (PC = 24) in this process, as in every jit test. For the default
//! runs the stubs' `tcir_x87` is pointed at the helper as it runs by default (`x87_default`: the
//! force 0x200 ORed into its control word, as fpu_pc.rs x87_cw_plain and round_cw do).
//!
//! Expected values (IEEE 754 directed rounding at the precision PC selects, Intel SDM vol. 1
//! 8.1.5.2 and 4.8.4): 1 - 2^-60 chopped is 1 - 2^-53 at 53 bits, 1 - 2^-24 at 24 bits;
//! 1 + 2^-60 rounded up is 1 + 2^-52 at 53 bits, 1 + 2^-23 at 24 bits. The multiply and divide
//! by 1 that follow are exact.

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
fn tc_x87_pc_fixed_directed_default() {
    // The interpreter and the harness honour PC = 24; the module's own force and helper below are
    // the default's. Holds the test lock.
    let _pc = crate::tests_exec::pc_scope(true);
    // tests_tcexec_x87win's tc_x87_window_directed_branch shape (no guest write, so the fixed
    // entry gets its PC = 24 copy).
    let (name, body) = case(
        "PC = 24 fixed entry: fld m32; fadd m32; fcom m32; fnstsw; test; jnz; fmul m32; fdiv m32",
        |a| {
            let mut join = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fadd(dword_ptr(esi + 4))?;
            a.fcom(dword_ptr(esi + 4))?;
            a.fnstsw(ax)?;
            a.test(ebx, 1)?;
            a.jnz(join)?;
            a.fmul(dword_ptr(esi + 8))?;
            a.set_label(&mut join)?;
            a.fdiv(dword_ptr(esi + 12))?;
            a.ret()
        },
    );
    // (control word, the addend, the 53-bit result, the 24-bit result.)
    let cases = [
        (
            0x0c7fu16,
            -2f32.powi(-60),
            0x3fef_ffff_ffff_ffffu64,
            0x3fef_ffff_e000_0000u64,
        ),
        (
            0x087f,
            2f32.powi(-60),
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
    let ll = llvm::module_tc_x87(&[&r], &|_| None, false);
    let pc24 = format!("define internal i64 @t_{CODE:x}_pc24(");
    assert!(ll.contains(&pc24), "the fixed entry's PC = 24 copy\n{ll}");
    assert!(ll.contains("and i32 %cwf, 2816"), "its PC test\n{ll}");
    assert!(ll.contains(&format!("define internal i64 @t_{CODE:x}_pc53(")));
    crate::tests_tcexec_x87pcdefault::pc_tests(&ll);
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_x87_pc_fixed_directed_default",
        &[CODE],
    ) else {
        return;
    };
    let slot = m.ptrs[x87];
    let helper = unsafe { *slot };
    for (cw, add, want53, want24) in cases {
        for branch in [0u32, 1] {
            // The default, PC = 24 on, the default again: the same compiled code.
            for (force, want) in [(0x200u16, want53), (0, want24), (0x200, want53)] {
                let what = format!("cw {cw:#06x}, ebx {branch}, force {force:#x}");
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
                (r.esi, r.ebx, r.esp) = (DATA, branch, STACK);
                ctx.memory.write::<u32>(STACK, DONE);
                for (i, v) in [1.0f32, add, 1.0, 1.0].into_iter().enumerate() {
                    ctx.memory.write::<f32>(DATA + 4 * i as u32, v);
                }
                let mem = ctx.memory.base_ptr();
                let stp = unsafe {
                    (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
                };
                let calls = unsafe { *m.calls[x87] };
                let x = unsafe { (m.fns[0])(stp, mem, CODE) };
                // The PC=24 copy still retries exact quotients on a boundary.
                if force != 0 {
                    assert_eq!(unsafe { *m.calls[x87] }, calls, "{what}: used helper");
                }
                assert_eq!(
                    ((x >> 32) as u32, x as u32),
                    (ir::EXIT_RET, DONE),
                    "{what}: the exit"
                );
                assert_eq!(ctx.cpu.fpu.st_top, 7, "{what}: one value pushed");
                let got = ctx.cpu.fpu.st0().to_bits();
                assert_eq!(got, want, "{what}: {got:#018x}, want {want:#018x}");
            }
        }
    }
    unsafe { *slot = helper };
}

#[test]
fn tc_x87_pc_fixed_dependent_products() {
    use crate::tests_tcexec_fns::{Hooks, check_ir, fun};

    let _pc = crate::tests_exec::pc_scope(true);
    let modes = [
        0x027f, 0x0a7f, 0x0e7f, 0x0b7f, 0x0f7f, 0x087f, 0x0c7f, 0x047f,
    ];
    let cases = [
        // Exact prefix, inverse-check failures, and products whose
        // multiplier needs more than 29 significant bits.
        (1.5, 0.25, -0.25, 2.5),
        (1.0, 2f32.powi(-59), 0.75, -1.5),
        (1.0, -2f32.powi(-59), -0.75, 1.5),
        (1.0, 2f32.powi(-31), 1.0000001, -1.5),
        (1.0, 2f32.powi(-29), -1.0000001, 3.0),
        (-0.0, 0.0, 1.0, -0.0),
        (0.0, 1.0, 2f32.powi(-59), 1.0),
        (f32::from_bits(1), -f32::MIN_POSITIVE, 2.0, f32::MAX),
        (f32::MAX, -f32::MAX, f32::MAX, 0.5),
        (f32::INFINITY, 0.25, 0.0, -2.5),
        (2.5, 1.0, f32::from_bits(0x7f80_0001), 1.0),
    ];
    for shape in 0..4 {
        let (name, body) = case("fixed entry with dependent x87 products", move |a| {
            let mut join = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fsub(dword_ptr(esi + 4))?;
            a.fld(dword_ptr(esi + 4))?;
            a.fsubr(dword_ptr(esi))?;
            if shape == 1 {
                a.fcom(dword_ptr(esi))?; // cannot delay corrections across FCOM
            }
            a.fld(st1)?;
            a.fmul(dword_ptr(esi + 8))?;
            a.fld(dword_ptr(esi + 12))?;
            a.fmul_2(st0, st2)?;
            a.fxch(st0, st2)?;
            if shape == 3 {
                // The next product has two dependent inputs. Finish the
                // group before using either, even in popped slots.
                a.fmul_2(st0, st3)?;
            } else {
                a.fmul(dword_ptr(esi + 8))?;
            }
            a.fxch(st0, st3)?;
            a.fmul(dword_ptr(esi + 12))?;
            a.faddp(st1, st0)?;
            a.fxch(st0, st2)?;
            a.faddp(st1, st0)?;
            a.fmul(dword_ptr(esi + 8))?; // start of second reduction
            a.fadd_2(st0, st1)?;
            a.fcom(dword_ptr(esi + 4))?;
            a.fnstsw(ax)?;
            a.test(ebx, 1)?;
            a.jnz(join)?;
            a.fmul(dword_ptr(esi + 8))?;
            a.set_label(&mut join)?;
            a.fadd(dword_ptr(esi + 12))?;
            a.ret()
        });
        check_ir(
            "tc_x87_pc_fixed_dependent_products",
            vec![fun(&name, body, vec![])],
            cases.len() * modes.len() * 2,
            &Hooks {
                prep: &|k, ctx| {
                    let (a, b, c, d) = cases[k / 2 % cases.len()];
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = modes[k / 2 / cases.len()];
                    ctx.cpu.regs.ebx = k as u32 & 1;
                    for (i, v) in [a, b, c, d].into_iter().enumerate() {
                        ctx.memory.write::<f32>(DATA + i as u32 * 4, v);
                    }
                },
                ..Hooks::none()
            },
            shape == 2,
            |ll| {
                if shape != 2 {
                    let copies = ll
                        .split_once("define internal i64 @t_1000_pc53(")
                        .unwrap()
                        .1;
                    let (pc53, rest) = copies
                        .split_once("define internal i64 @t_1000_pc24(")
                        .unwrap();
                    assert_eq!(pc53.contains("_correct_sums"), shape != 1);
                    assert!(
                        !rest
                            .split("define ")
                            .next()
                            .unwrap()
                            .contains("_correct_sums")
                    );
                    if shape != 1 {
                        let (fast, slow) = pc53.split_once("_correct_sums").unwrap();
                        assert!(fast.contains("_small"));
                        let count = if shape == 3 { 2 } else { 4 };
                        assert_eq!(fast.matches(" = fmul double ").count(), count);
                        assert!(slow.contains("fixr = fmul double"));
                    }
                }
            },
        );
    }
}
