//! P1: `X87F32Plan` must narrow x87 operations to `f32` only when the result cannot differ
//! from `f64`: a single `add`/`sub`/`mul`/`div`/`sqrt` (plus exact `neg`/`abs`/load/store/copy/
//! `fxch`/`fcmov`) fed by loaded `m32fp` values or exact `f32` constants and consumed only by
//! `m32fp` stores, or a compare of loaded `m32fp`/exact-constant values. Longer chains,
//! computed values fed into a compare, and loop-carried computed values must stay `f64`.

use crate::llvm;
use crate::tests_tcexec_fns::{CODE, DATA, Hooks, Out, b, check_ir, fun, lower_leaf};
use iced_x86::code_asm::*;
use std::collections::HashMap;

#[test]
fn x87_f32_narrowing_keeps_chains_compares_and_loops_in_f64_while_narrowing_single_ops() {
    // 1. sqrt(x*x + y*y) with x = y = 1e20f32: overflows to +inf in f32, ~1.4142135e20 in f64.
    let hypot_fn = || {
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fmul_2(st0, st0)?;
            a.fld(dword_ptr(esi + 4))?;
            a.fmul_2(st0, st0)?;
            a.faddp(st1, st0)?;
            a.fsqrt()?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        })
    };

    // 2. Single op feeding compare: fld a; fmul b; fcomp c (a = b = 1 + 2^-23, c = (a*b) as f32).
    // In f32, a*b == c; in f64, (a as f64)*(b as f64) > (c as f64).
    let mul_cmp_fn = || {
        b(|a| {
            let mut eq = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fcomp(dword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
            a.sahf()?;
            a.je(eq)?;
            a.mov(eax, 0)?;
            a.ret()?;
            a.set_label(&mut eq)?;
            a.mov(eax, 1)?;
            a.ret()
        })
    };

    // 3. Multi-op feeding compare: fld a; fmul b; fadd c; fcomp d.
    let fma_cmp_fn = || {
        b(|a| {
            let mut eq = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fadd(dword_ptr(esi + 8))?;
            a.fcomp(dword_ptr(esi + 12))?;
            a.fnstsw(ax)?;
            a.sahf()?;
            a.je(eq)?;
            a.mov(eax, 0)?;
            a.ret()?;
            a.set_label(&mut eq)?;
            a.mov(eax, 1)?;
            a.ret()
        })
    };

    // 4. Loop-carried float dot product: [16777216.0, 0.5, 0.5, 1.0] . [1, 1, 1, 1]
    // In f32: 16777216.0 (each small add rounds to even); in f64: 16777218.0f32.
    let loop_dot_fn = || {
        b(|a| {
            let mut lp = a.create_label();
            a.xor(ecx, ecx)?;
            a.fldz()?;
            a.set_label(&mut lp)?;
            a.fld(dword_ptr(esi + ecx * 4))?;
            a.fmul(dword_ptr(esi + ecx * 4 + 16))?;
            a.faddp(st1, st0)?;
            a.inc(ecx)?;
            a.cmp(ecx, 4)?;
            a.jne(lp)?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        })
    };

    // Execute all four against the interpreter (which executes x87 in f64) AND explicit f64 oracle.
    check_ir(
        "p1_x87_hypot_f64",
        vec![fun("hypot", hypot_fn(), vec![])],
        1,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<f32>(DATA, 1e20f32);
                ctx.memory.write::<f32>(DATA + 4, 1e20f32);
            },
            oracle: &|_, _, c: &Out, i: &Out| {
                let got =
                    f32::from_bits(u32::from_le_bytes(c.mem[0x100..0x104].try_into().unwrap()));
                let want =
                    f32::from_bits(u32::from_le_bytes(i.mem[0x100..0x104].try_into().unwrap()));
                if got.is_finite() && got.to_bits() == want.to_bits() {
                    Vec::new()
                } else {
                    vec![format!(
                        "hypot: got {got} ({:#x}), want {want} ({:#x})",
                        got.to_bits(),
                        want.to_bits()
                    )]
                }
            },
        },
        |_| {},
    );

    let one_plus_eps = f32::from_bits(1.0f32.to_bits() + 1); // 1 + 2^-23
    let prod_f32 = one_plus_eps * one_plus_eps;
    check_ir(
        "p1_x87_mul_cmp_f64",
        vec![fun("mul_cmp", mul_cmp_fn(), vec![])],
        1,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<f32>(DATA, one_plus_eps);
                ctx.memory.write::<f32>(DATA + 4, one_plus_eps);
                ctx.memory.write::<f32>(DATA + 8, prod_f32);
            },
            oracle: &|_, _, c: &Out, i: &Out| {
                if c.regs[0] == 0 && i.regs[0] == 0 {
                    Vec::new()
                } else {
                    vec![format!(
                        "mul_cmp: got eax={}, interp eax={}",
                        c.regs[0], i.regs[0]
                    )]
                }
            },
        },
        |_| {},
    );

    check_ir(
        "p1_x87_fma_cmp_f64",
        vec![fun("fma_cmp", fma_cmp_fn(), vec![])],
        1,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<f32>(DATA, one_plus_eps);
                ctx.memory.write::<f32>(DATA + 4, one_plus_eps);
                ctx.memory.write::<f32>(DATA + 8, -1.0f32);
                ctx.memory.write::<f32>(DATA + 12, prod_f32 - 1.0f32);
            },
            oracle: &|_, _, c: &Out, i: &Out| {
                if c.regs[0] == 0 && i.regs[0] == 0 {
                    Vec::new()
                } else {
                    vec![format!(
                        "fma_cmp: got eax={}, interp eax={}",
                        c.regs[0], i.regs[0]
                    )]
                }
            },
        },
        |_| {},
    );

    check_ir(
        "p1_x87_loop_dot_f64",
        vec![fun("loop_dot", loop_dot_fn(), vec![])],
        1,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.fpu.st_top = 8;
                let xs = [16_777_216.0f32, 0.5, 0.5, 1.0];
                let ys = [1.0f32, 1.0, 1.0, 1.0];
                for k in 0..4 {
                    ctx.memory.write::<f32>(DATA + k as u32 * 4, xs[k]);
                    ctx.memory.write::<f32>(DATA + 16 + k as u32 * 4, ys[k]);
                }
            },
            oracle: &|_, _, c: &Out, i: &Out| {
                let got =
                    f32::from_bits(u32::from_le_bytes(c.mem[0x100..0x104].try_into().unwrap()));
                let want =
                    f32::from_bits(u32::from_le_bytes(i.mem[0x100..0x104].try_into().unwrap()));
                if got == 16_777_218.0f32 && got.to_bits() == want.to_bits() {
                    Vec::new()
                } else {
                    vec![format!(
                        "loop_dot: got {got} ({:#x}), want {want} ({:#x})",
                        got.to_bits(),
                        want.to_bits()
                    )]
                }
            },
        },
        |_| {},
    );

    // 5. Positive checks: single op -> m32, sign/abs + sqrt -> m32, compare of loaded m32s,
    // and loop scaling by a loaded (non-computed) invariant scalar STILL narrow to `float`!
    let single_mul = b(|a| {
        a.fld(dword_ptr(esi))?;
        a.fmul(dword_ptr(esi + 4))?;
        a.fstp(dword_ptr(edi))?;
        a.ret()
    });
    let neg_abs_sqrt = b(|a| {
        a.fld(dword_ptr(esi))?;
        a.fchs()?;
        a.fabs()?;
        a.fsqrt()?;
        a.fchs()?;
        a.fstp(dword_ptr(edi))?;
        a.ret()
    });
    let loaded_cmp = b(|a| {
        let mut lt = a.create_label();
        a.fld(dword_ptr(esi))?;
        a.fcomp(dword_ptr(esi + 4))?;
        a.fnstsw(ax)?;
        a.sahf()?;
        a.jb(lt)?;
        a.mov(eax, 0)?;
        a.ret()?;
        a.set_label(&mut lt)?;
        a.mov(eax, 1)?;
        a.ret()
    });
    let scale_loop = b(|a| {
        let mut lp = a.create_label();
        a.xor(ecx, ecx)?;
        a.fld(dword_ptr(esi + 32))?; // loop-invariant loaded f32 scalar in st(0)
        a.set_label(&mut lp)?;
        a.fld(dword_ptr(esi + ecx * 4))?;
        a.fmul_2(st0, st1)?;
        a.fstp(dword_ptr(edi + ecx * 4))?;
        a.inc(ecx)?;
        a.cmp(ecx, 4)?;
        a.jne(lp)?;
        a.fstp(st0)?;
        a.ret()
    });

    for (name, body, want_ir, loop_depth1) in [
        ("single_mul", single_mul, "fmul float", false),
        ("neg_abs_sqrt", neg_abs_sqrt, "llvm.sqrt.f32", false),
        ("loaded_cmp", loaded_cmp, "fcmp ult float", false),
        ("scale_loop", scale_loop, "fmul float", true),
    ] {
        let mut region = lower_leaf(CODE, body);
        region.entries.retain(|&(pc, _)| pc == region.pc);
        let mut dmap = HashMap::new();
        for (bi, blk) in region.blocks.iter().enumerate() {
            dmap.insert(blk.pc, if loop_depth1 && bi > 0 { 1 } else { 0 });
        }
        let depths = HashMap::from([(region.pc, dmap)]);
        let ll = llvm::module_tc_addressed(
            &[&region],
            &|_| None,
            true,
            Some(&depths),
            Default::default(),
        );
        assert!(ll.contains(want_ir), "{name}: missing `{want_ir}` in\n{ll}");
        assert!(
            !ll.contains("fpext float"),
            "{name}: unexpected fpext in\n{ll}"
        );
        assert!(
            !ll.contains("fptrunc double"),
            "{name}: unexpected fptrunc in\n{ll}"
        );
    }
}
