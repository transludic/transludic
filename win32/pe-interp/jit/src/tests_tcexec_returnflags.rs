//! A function none of whose callers reads the flags it returns with doesn't store them
//! (tc codegen/callflags.rs marks the others): the flags word is as it was at the entry, and
//! everything else as the interpreter leaves it.

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Flags, Memory};

use crate::tests_tcexec_fns::{
    CODE, SPAN, b, diff, init, install_leaf, interp_until, load, out, stubs,
};
use crate::{facts::ARITH, ir, llvm};

const CALLEE: u32 = CODE + SPAN;

fn emit(r: &ir::Region, others: &[&ir::Region], marks: &[u32]) -> String {
    let mut plan = llvm::Indirect::default();
    plan.return_flags(marks.iter().copied().collect());
    let by_pc = others.iter().map(|r| (r.pc, *r)).collect();
    let resolve = |pc: u32| (pc != r.pc).then(|| format!("tcc_{pc:x}"));
    llvm::module_tc_linked(r, &by_pc, &resolve, &plan).0
}

#[test]
fn only_a_marked_function_stores_flags() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    // Two returns with different flags.
    let r = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            let mut other = a.create_label();
            a.add(eax, ecx)?;
            a.jc(other)?;
            a.sub(edx, eax)?;
            a.ret()?;
            a.set_label(&mut other)?;
            a.xor(ebx, ebx)?;
            a.ret()
        }),
    );
    for marked in [false, true] {
        let ll = emit(&r, &[], if marked { &[CODE] } else { &[] });
        let name = format!("tc_returnflags_{marked}");
        let Some(m) = load(&ll, &stubs(&Default::default()), &name, &[CODE]) else {
            return;
        };
        for k in 0..16 {
            init(&mut ctx, k);
            let entry = ctx.cpu.flags.bits();
            let ret = interp_until(&mut ctx, CODE, 100, None).unwrap();
            let want = out(&ctx, ret);
            init(&mut ctx, k);
            let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            let got = out(&ctx, ret);
            let bad = diff(&got, &want, if marked { ARITH } else { 0 });
            assert!(bad.is_empty(), "{name} {k}: {bad:?}");
            if !marked {
                assert_eq!(got.flags, entry, "{name} {k}");
            }
        }
    }
}

/// The callee returns with the direction flag set, and the caller's copy goes down: tc marks a
/// function that writes it. The arithmetic flags its caller doesn't read come along.
#[test]
fn a_callees_direction_flag_reaches_its_caller() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let caller = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            a.call(CALLEE as u64)?;
            a.mov(ecx, 3)?;
            a.rep().movsd()?;
            a.call(CALLEE as u64)?;
            a.cld()?;
            a.ret()
        }),
    );
    let callee = install_leaf(
        &mut ctx,
        CALLEE,
        b(|a| {
            a.add(eax, 1)?;
            a.std()?;
            a.ret()
        }),
    );
    let modules = [
        emit(&caller, &[&callee], &[CODE, CALLEE]),
        emit(&caller, &[], &[CODE, CALLEE]),
    ];
    for (k, ll) in modules.iter().enumerate() {
        let name = format!("tc_returnflags_df{k}");
        let glue = stubs(&[CALLEE].into());
        let Some(m) = load(ll, &glue, &name, &[CODE]) else {
            return;
        };
        init(&mut ctx, 1);
        let ret = interp_until(&mut ctx, CODE, 100, None).unwrap();
        let want = out(&ctx, ret);
        assert!(!ctx.cpu.flags.contains(Flags::DF));
        init(&mut ctx, 1);
        let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        let bad = diff(&out(&ctx, ret), &want, ARITH);
        assert!(bad.is_empty(), "{name}: {bad:?}");
    }
}
