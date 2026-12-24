//! A divide error's handler that replaces a function while a loop that calls it through a pointer
//! is running: the loop has inlined that function and checked once that the program still has it,
//! and after the fault it must check again.

use std::collections::{BTreeSet, HashMap};

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::Asm;
use crate::tests_tcexec::{DivMode, with_div_mode, with_rebind};
use crate::tests_tcexec_fns::{CODE, DATA, DONE, SPAN, STACK, b, init, install_leaf, load, stubs};
use crate::{ir, llvm};

const LEAF: u32 = CODE + SPAN;
/// The guarded leaf's callee, never called here.
const NESTED: u32 = LEAF + SPAN;
const TABLE: u32 = DATA + 0x400;
const TRIPS: u32 = 5;

/// What the module inlines.
fn old(ctx: &mut Context, _: u32) -> u32 {
    ctx.cpu.regs.ecx += 1;
    ctx.pop32()
}

/// What the handler puts in its place.
fn new(ctx: &mut Context, _: u32) -> u32 {
    ctx.cpu.regs.ecx += 10;
    ctx.pop32()
}

unsafe extern "C" fn cached(st: *mut u8) -> u32 {
    unsafe { runtime::tcir::cached_leaf(st, LEAF, old) }
}

/// Each trip calls `leaf` through the table, and trip ESI divides by 0. ECX counts 1 for each
/// call of the inlined function and 10 for each of its replacement.
fn rebind(leaf: Asm, shape: &str) {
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
            let mut again = a.create_label();
            let mut skip = a.create_label();
            a.set_label(&mut again)?;
            a.call(dword_ptr(eax * 4 + TABLE))?;
            a.cmp(eax, esi)?;
            a.jne(skip)?;
            a.div(ebp)?;
            a.set_label(&mut skip)?;
            a.inc(eax)?;
            a.cmp(eax, ebx)?;
            a.jb(again)?;
            a.ret()
        }),
    );
    let leaf = install_leaf(&mut ctx, LEAF, leaf);
    for i in 0..TRIPS {
        ctx.memory.write::<u32>(TABLE + 4 * i, LEAF);
    }
    let regions = [caller, leaf];
    let plan = llvm::Indirect::new(&regions, ctx.memory.bytes, |_| true);
    assert_eq!(plan.targets(), BTreeSet::from([LEAF]));
    let by_pc: HashMap<u32, &ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let (ll, _) = llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &plan);
    assert!(ll.contains("%checked = alloca i32"), "{ll}");
    let define = format!("define internal i64 @t_{LEAF:x}(");
    let copy = ll.lines().find(|l| l.starts_with(&define));
    assert!(copy.is_some_and(|l| l.contains(shape)), "{copy:?}");
    let mut support = stubs(&BTreeSet::from([NESTED]));
    support += &format!(
        "define i32 @tcic_{LEAF:x}(ptr %st) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st)\n  ret i32 %r\n}}\n",
        cached as *const () as usize
    );
    let Some(m) = load(&ll, &support, "rebind", &[CODE]) else {
        return;
    };
    for fault in [TRIPS, 0, 1, TRIPS - 1] {
        ctx.funcs = runtime::CodeMap::made(&[(LEAF, old)]);
        ctx.func_cache.fill((0, None));
        init(&mut ctx, 0);
        ctx.unwinding = false;
        let r = &mut ctx.cpu.regs;
        (r.eax, r.ecx, r.edx, r.ebx) = (0, 0, 0, TRIPS);
        (r.esi, r.ebp) = (fault, 0);
        let mut pc = 0;
        let faults = with_rebind(runtime::CodeMap::made(&[(LEAF, new)]), || {
            with_div_mode(DivMode::Rebind, || {
                pc = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            })
        });
        let before = TRIPS.min(fault + 1);
        assert_eq!((pc, faults), (DONE, u32::from(fault < TRIPS)));
        let r = &ctx.cpu.regs;
        assert_eq!(
            (r.eax, r.ecx, r.esp),
            (TRIPS, before + 10 * (TRIPS - before), STACK + 4),
            "the divide faults in trip {fault}"
        );
    }
}

#[test]
fn a_divide_handler_replaces_an_inlined_leaf() {
    let leaf = b(|a| {
        a.inc(ecx)?;
        a.ret()
    });
    rebind(leaf, "ptr %st, ptr %mem");
}

/// The leaf's own copy holds the loop's record of checked targets.
#[test]
fn a_divide_handler_replaces_a_guarded_callback() {
    let leaf = b(|a| {
        let mut skip = a.create_label();
        a.test(edx, edx)?;
        a.jz(skip)?;
        a.call(NESTED as u64)?;
        a.set_label(&mut skip)?;
        a.inc(ecx)?;
        a.ret()
    });
    rebind(leaf, "ptr %checked, ptr %mem");
}
