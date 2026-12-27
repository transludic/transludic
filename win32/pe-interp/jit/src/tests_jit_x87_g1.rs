//! G1 & G8: JIT lowers `ffree st(0); fincstp` as tc does, keeps x87 ring/tag state across
//! fallbacks within a JIT block when no compiled x87 op intervenes (`fincstp ... fdecstp`),
//! and does not flatten x87 on a declined cold JIT hook call. Tested with three values on the
//! x87 stack through the JIT, native tc IR, and wasm (`check_ir` / `tcexec_wasm.sh`).

use iced_x86::code_asm::*;
use runtime::interp_api::{add_code_range, set_enabled};
use runtime::{CPU, Context, Memory};

use crate::tests_exec::{CODE, DATA, DONE, STACK, serial};
use crate::tests_tcexec_fns::{Hooks, Out, assemble, b, check_ir, fun};
use crate::{Ent, Jit, diff_run};

fn setup_jit_region(code: &[u8]) -> (Context, Jit, usize) {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(code);
    set_enabled(true);
    add_code_range(CODE, CODE + 0x1000, true);
    let mut j = Jit::new(&ctx).expect("jit slot");
    j.sync = true;
    j.log_stores = true;
    j.pending.push(CODE);
    j.map.insert(CODE, Ent::Pending(0));
    j.compile_batch(&ctx);
    let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
        panic!("region at {CODE:#x} did not compile");
    };
    (ctx, j, i)
}

/// G1 part 1: `ffree st(0); fincstp` with THREE values on the x87 stack is lowered inline in
/// the JIT (0 fallbacks) and matches the interpreter via `diff_run`.
#[test]
fn jit_ffree_st0_fincstp_three_values() {
    let _serial = serial();
    let code = assemble(
        &b(|a| {
            a.fld(qword_ptr(esi))?; // 10.0 (becomes st(2))
            a.fld(qword_ptr(esi + 8))?; // 20.0 (becomes st(1))
            a.fld(qword_ptr(esi + 16))?; // 30.0 (becomes st(0))
            a.ffree(st0)?;
            a.fincstp()?;
            a.fstp(qword_ptr(edi))?; // must store 20.0
            a.fstp(qword_ptr(edi + 8))?; // must store 10.0
            a.ret()
        }),
        CODE,
        "jit_ffree_fincstp_3",
    );
    let (mut ctx, mut j, i) = setup_jit_region(&code);
    // Verify `ffree st(0); fincstp` lowered inline with 0 fallbacks in the JIT.
    let f = crate::form_region(
        CODE,
        |a| ctx.memory.read::<[u8; 64]>(a),
        ctx.memory.bytes.len(),
        &|a| (CODE..CODE + 0x1000).contains(&a),
    )
    .expect("form")
    .0;
    let (_, stats) = crate::front::lower_cfg(
        &f,
        crate::front::X87Cfg {
            cw: None,
            unnoted: 0,
        },
    );
    assert_eq!(
        stats.fallbacks, 0,
        "ffree st(0); fincstp must lower inline in the JIT"
    );

    ctx.cpu = CPU::default();
    ctx.cpu.regs.esp = STACK;
    ctx.cpu.regs.esi = DATA;
    ctx.cpu.regs.edi = DATA + 32;
    ctx.memory.write::<u32>(STACK, DONE);
    ctx.memory.write::<f64>(DATA, 10.0);
    ctx.memory.write::<f64>(DATA + 8, 20.0);
    ctx.memory.write::<f64>(DATA + 16, 30.0);

    let (_, bad) = diff_run(&mut j, &mut ctx, i);
    assert!(bad.is_empty(), "diff_run mismatches: {bad:?}");
    assert_eq!(ctx.memory.read::<f64>(DATA + 32), 20.0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 40), 10.0);
}

/// G1 part 2: `fincstp; <non-x87>; fdecstp` with THREE values in one JIT block preserves x87
/// ring/tag state across the two fallbacks and then hands the intact 3-value stack to compiled
/// `fstp` instructions. Without G1, `to_plain()` after `fincstp` collapses/drops the rotated
/// ring and `fdecstp` corrupts the stack.
#[test]
fn jit_fincstp_fdecstp_three_values_preserves_ring_across_fallbacks() {
    let _serial = serial();
    let code = assemble(
        &b(|a| {
            a.fld(qword_ptr(esi))?; // 10.0
            a.fld(qword_ptr(esi + 8))?; // 20.0
            a.fld(qword_ptr(esi + 16))?; // 30.0
            a.fincstp()?; // fallback 1: rotates TOP -> st(0)=20, st(1)=10, st(7)=30
            a.add(eax, 1)?; // compiled non-x87 op between fallbacks
            a.fdecstp()?; // fallback 2: rotates TOP back -> st(0)=30, st(1)=20, st(2)=10
            a.fstp(qword_ptr(edi))?; // must store 30.0
            a.fstp(qword_ptr(edi + 8))?; // must store 20.0
            a.fstp(qword_ptr(edi + 16))?; // must store 10.0
            a.ret()
        }),
        CODE,
        "jit_fincstp_fdecstp_3",
    );
    let (mut ctx, mut j, i) = setup_jit_region(&code);

    ctx.cpu = CPU::default();
    ctx.cpu.regs.eax = 41;
    ctx.cpu.regs.esp = STACK;
    ctx.cpu.regs.esi = DATA;
    ctx.cpu.regs.edi = DATA + 32;
    ctx.memory.write::<u32>(STACK, DONE);
    ctx.memory.write::<f64>(DATA, 10.0);
    ctx.memory.write::<f64>(DATA + 8, 20.0);
    ctx.memory.write::<f64>(DATA + 16, 30.0);

    let (_, bad) = diff_run(&mut j, &mut ctx, i);
    assert!(bad.is_empty(), "diff_run mismatches: {bad:?}");
    assert_eq!(ctx.cpu.regs.eax, 42);
    assert_eq!(ctx.memory.read::<f64>(DATA + 32), 30.0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 40), 20.0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 48), 10.0);
}

/// G1: `ffree st(0); fincstp` with THREE values through `check_ir` (covers native x86-64 AND
/// wasm via `tcexec_wasm.sh`).
#[test]
fn tc_ffree_st0_fincstp_three_values() {
    check_ir(
        "tc_ffree_st0_fincstp_three_values",
        vec![fun(
            "ffree_fincstp_3",
            b(|a| {
                a.fld(qword_ptr(esi))?; // 10.0 (st(2))
                a.fld(qword_ptr(esi + 8))?; // 20.0 (st(1))
                a.fld(qword_ptr(esi + 16))?; // 30.0 (st(0))
                a.ffree(st0)?;
                a.fincstp()?;
                a.fstp(qword_ptr(edi))?; // 20.0
                a.fstp(qword_ptr(edi + 8))?; // 10.0
                a.ret()
            }),
            vec![],
        )],
        1,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x037f;
                ctx.memory.write::<f64>(DATA, 10.0);
                ctx.memory.write::<f64>(DATA + 8, 20.0);
                ctx.memory.write::<f64>(DATA + 16, 30.0);
                ctx.cpu.regs.esi = DATA;
                ctx.cpu.regs.edi = DATA + 32;
            },
            oracle: &|_, _, c: &Out, _| {
                let first = f64::from_bits(u64::from_le_bytes(c.mem[32..40].try_into().unwrap()));
                let second = f64::from_bits(u64::from_le_bytes(c.mem[40..48].try_into().unwrap()));
                if first != 20.0 || second != 10.0 || c.fpu.0 != 8 {
                    return vec![format!(
                        "ffree+fincstp 3 values: got ({first}, {second}) top={}, want (20.0, 10.0) top=8",
                        c.fpu.0
                    )];
                }
                Vec::new()
            },
        },
        |_| {},
    );
}
