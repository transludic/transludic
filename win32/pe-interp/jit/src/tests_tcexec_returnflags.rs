//! A function none of whose callers reads the flags it returns with doesn't store them
//! (tc codegen/callflags.rs marks the others): the flags word is as it was at the entry, and
//! everything else as the interpreter leaves it.

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Flags, Memory};

use crate::tests_tcexec_fns::{
    CODE, SPAN, b, blocks_of, diff, init, install_leaf, interp_until, load, load_modules, out,
    stubs,
};
use crate::{facts::ARITH, front, ir, llvm};

const CALLEE: u32 = CODE + SPAN;

fn emit(r: &ir::Region, others: &[&ir::Region], marks: &[u32]) -> String {
    let mut plan = llvm::Indirect::default();
    plan.return_flags(marks.iter().copied().collect());
    let by_pc = others.iter().map(|r| (r.pc, *r)).collect();
    let resolve = |pc: u32| (pc != r.pc).then(|| format!("tcc_{pc:x}"));
    llvm::module_tc_linked(r, &by_pc, &resolve, false, &plan).0
}

#[test]
fn only_a_marked_function_stores_flags() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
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
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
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

/// Three functions share a body (tc_shared_tail_entries) and only the shortest one is marked:
/// the body belongs to the longest and has to store the flags all the same.
#[test]
fn a_shared_body_stores_for_each_of_its_functions() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let starts = [CODE, CODE + 8, CODE + 16];
    let first = CODE + 32;
    // Jumps to the next block, then fld dword [esi]; fmul dword [esi+4]; fstp qword [edi]; ret.
    let mut suffix = [0xeb, 0].repeat(18);
    suffix.extend([0xd9, 0x06, 0xd8, 0x4e, 4, 0xdd, 0x1f, 0xc3]);
    let mut regions = Vec::new();
    for (i, &pc) in starts.iter().enumerate() {
        let target = first + 2 * i as u32;
        // cmp ecx, 3; jmp target.
        let head = [0x83, 0xf9, 3, 0xeb, (target - pc - 5) as u8];
        ctx.memory[pc..][..head.len()].copy_from_slice(&head);
        let mut blocks = blocks_of(&head, pc, &[]);
        blocks.extend(blocks_of(&suffix[2 * i..], target, &[]));
        let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
        let f = front::tcfn::form(pc, &refs).unwrap();
        regions.push(front::tcfn::lower(&f).0);
    }
    ctx.memory[first..][..suffix.len()].copy_from_slice(&suffix);
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.return_flags([starts[2]].into());
    let ll: Vec<_> = regions
        .iter()
        .map(|r| llvm::module_tc_linked(r, &by_pc, &|_| None, false, &plan).0)
        .collect();
    assert!(ll[0].contains("define hidden i64 @t_1000_shared"));
    let stubs = stubs(&Default::default());
    let mut modules: Vec<_> = ll.iter().map(String::as_str).collect();
    modules.push(&stubs);
    let Some(m) = load_modules(&modules, "returnflags_shared", &starts) else {
        return;
    };
    for k in 0..16 {
        init(&mut ctx, k);
        let ret = interp_until(&mut ctx, starts[2], 100, None).unwrap();
        let want = out(&ctx, ret);
        init(&mut ctx, k);
        let ret = runtime::tcir::enter(&mut ctx, starts[2], starts[2], m.fns[2]);
        let bad = diff(&out(&ctx, ret), &want, ARITH);
        assert!(bad.is_empty(), "{k}: {bad:?}");
    }
}
