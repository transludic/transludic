//! F2: in compiled IR mode, a lone `ffree st(0)` pops the x87 stack (and a following `fincstp`
//! is a no-op), matching `64f95f635` and `tc`'s depth analysis (Build engine's `slopevlin`
//! pattern: a function ending in a lone `ffree st(0)` called repeatedly must not leak x87 slots).

use std::collections::BTreeSet;

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, Hooks, Out, STACK, assemble, b, blocks_of, check_ir, fun, load, stubs,
};
use crate::{front, ir, llvm};

#[test]
fn compiled_lone_ffree_st0_pops_nine_times_without_overflow() {
    let _serial = crate::tests_exec::serial();
    // 1. Build engine slopevlin pattern: a compiled function ending in a lone `ffree st(0)`
    // called 9 times, followed by an `fld` whose stored value is verified.
    let slope_body = case("slopevlin_lone_ffree", |a| {
        a.fld(qword_ptr(esi))?;
        a.ffree(st0)?;
        a.ret()
    })
    .1;
    let load_body = case("post_ffree_fld", |a| {
        a.fld(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    })
    .1;

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let slope_bytes = assemble(&slope_body, CODE, "slope");
    let load_pc = CODE + 0x100;
    let load_bytes = assemble(&load_body, load_pc, "load");
    for (o, x) in slope_bytes.iter().enumerate() {
        ctx.memory.write::<u8>(CODE + o as u32, *x);
    }
    for (o, x) in load_bytes.iter().enumerate() {
        ctx.memory.write::<u8>(load_pc + o as u32, *x);
    }

    let slope_blocks = blocks_of(&slope_bytes, CODE, &[]);
    let slope_refs: Vec<(u32, &[Instruction])> =
        slope_blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let slope_f = front::tcfn::form(CODE, &slope_refs).expect("slope form");
    let (slope_r, slope_st) = front::tcfn::lower(&slope_f);
    assert_eq!(slope_st.fallbacks, 0);
    ir::verify(&slope_r).unwrap();
    llvm::tc_check(&slope_r).unwrap();

    let load_blocks = blocks_of(&load_bytes, load_pc, &[]);
    let load_refs: Vec<(u32, &[Instruction])> =
        load_blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let load_f = front::tcfn::form(load_pc, &load_refs).expect("load form");
    let (load_r, load_st) = front::tcfn::lower(&load_f);
    assert_eq!(load_st.fallbacks, 0);
    ir::verify(&load_r).unwrap();
    llvm::tc_check(&load_r).unwrap();

    let ll = llvm::module_tc(&[&slope_r, &load_r], &|_| None);
    if let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "f2_ffree", &[CODE, load_pc]) {
        ctx.cpu = CPU::default();
        ctx.memory.write::<f64>(DATA, 1.25);
        ctx.memory.write::<f64>(DATA + 8, 42.5);
        ctx.memory.write::<f64>(DATA + 16, 0.0);
        ctx.cpu.regs.esi = DATA;
        ctx.cpu.regs.edi = DATA + 16;
        let mem = ctx.memory.base_ptr();
        let stp = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        };
        for iter in 0..9 {
            ctx.cpu.regs.esp = STACK;
            ctx.memory.write::<u32>(STACK, DONE);
            let x = unsafe { (m.fns[0])(stp, mem, CODE) };
            assert_eq!(
                ((x >> 32) as u32, x as u32),
                (ir::EXIT_RET, DONE),
                "iter {iter}"
            );
            assert_eq!(
                ctx.cpu.fpu.st_top, 8,
                "iter {iter}: lone ffree st(0) leaked x87 slot"
            );
        }
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        let x = unsafe { (m.fns[1])(stp, mem, load_pc) };
        assert_eq!(((x >> 32) as u32, x as u32), (ir::EXIT_RET, DONE));
        assert_eq!(ctx.cpu.fpu.st_top, 8);
        assert_eq!(ctx.memory.read::<f64>(DATA + 16), 42.5);
    }
    drop(_serial);

    // 2. Paired `ffree st(0); fincstp` pops once (fincstp is a no-op after ffree st(0)).
    check_ir(
        "ffree_fincstp_pair_pops_once",
        vec![fun(
            "ffree_fincstp",
            b(|a| {
                a.fld(qword_ptr(esi + 8))?; // 42.5 (becomes st(1))
                a.fld(qword_ptr(esi))?; // 1.25 (st(0))
                a.ffree(st0)?;
                a.fincstp()?;
                a.fstp(qword_ptr(edi))?; // must store 42.5
                a.ret()
            }),
            vec![],
        )],
        1,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x037f;
                ctx.memory.write::<f64>(DATA, 1.25);
                ctx.memory.write::<f64>(DATA + 8, 42.5);
                ctx.cpu.regs.esi = DATA;
                ctx.cpu.regs.edi = DATA + 16;
            },
            oracle: &|_, _, c: &Out, _| {
                let got = f64::from_bits(u64::from_le_bytes(c.mem[16..24].try_into().unwrap()));
                if got != 42.5 || c.fpu.0 != 8 {
                    return vec![format!(
                        "ffree+fincstp: got {got} top={}, want 42.5 top=8",
                        c.fpu.0
                    )];
                }
                Vec::new()
            },
        },
        |_| {},
    );
}
