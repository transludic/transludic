//! A function of many calls leaves the x87 state in the CPU in the blocks that have no x87 code,
//! and one that inlines a loop accumulator has registers of its own to pass to a leaf (codex
//! 1660f558a). A small helper called from such a block must still work on the CPU's state
//! (deusex-web issue 2945). The expected values are the exact sums and products (Intel SDM
//! vol. 2A: FADD, FMUL, FTST, FCHS, FISTP); the rest is compared with the interpreter.

use std::collections::{BTreeSet, HashMap};

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, SPAN, STACK, b, check_linked_call, install_leaf, load, stubs,
};
use crate::{ir, llvm};

/// Adds six products of the doubles at ESI and EBX, in two trips, and stores the sum at EDI.
const SUM: u32 = CODE + SPAN;
/// The helper that is called twice, from blocks without x87 code.
const HELPER: u32 = SUM + SPAN;
/// Counts in EBP. The module knows nothing of it.
const NEXT: u32 = HELPER + SPAN;
/// Returns the double at `VALUE`. The module knows nothing of it either.
const GET: u32 = NEXT + SPAN;

const A: [f64; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
const B: [f64; 6] = [0.5, 0.25, 2.0, 1.0, -1.0, 4.0];
/// 0.5 + 0.5 + 6 + 4 - 5 + 24
const TOTAL: f64 = 30.0;
const VALUE: u32 = DATA + 0x60;
/// Where the loop copies `VALUE` to: x87 code in the block that calls SUM.
const COPY: u32 = DATA + 0x68;
const X: u32 = DATA + 0x70;
const Y: u32 = DATA + 0x80;
const RESULTS: u32 = DATA + 0xa0;
const TOTALS: u32 = DATA + 0xc0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Helper {
    /// Returns X[0] * Y[0] + X[1] * Y[1], which the caller stores.
    Dot,
    /// Converts the magnitude of ST(0), which GET returned, to an integer, stores it at ECX and
    /// pops it.
    Convert,
}

fn body(helper: Helper) -> Asm {
    match helper {
        Helper::Dot => b(|a| {
            a.fld(qword_ptr(eax))?;
            a.fmul(qword_ptr(ecx))?;
            a.fld(qword_ptr(eax + 8))?;
            a.fmul(qword_ptr(ecx + 8))?;
            a.faddp(st1, st0)?;
            a.ret()
        }),
        Helper::Convert => b(|a| {
            let mut positive = a.create_label();
            a.ftst()?;
            a.fnstsw(ax)?;
            a.test(ah, 1)?;
            a.jz(positive)?;
            a.fchs()?;
            a.set_label(&mut positive)?;
            a.fistp(dword_ptr(ecx))?;
            a.ret()
        }),
    }
}

/// The caller, and the module's other functions, installed in `ctx`.
fn install(ctx: &mut Context, helper: Helper) -> [ir::Region; 3] {
    let caller = b(move |a| {
        let mut again = a.create_label();
        a.mov(edx, 2)?;
        a.call(NEXT as u64)?;
        a.set_label(&mut again)?;
        a.mov(esi, DATA)?;
        a.mov(ebx, DATA + 0x30)?;
        a.fld(qword_ptr(VALUE))?;
        a.fstp(qword_ptr(COPY))?;
        a.call(SUM as u64)?;
        a.add(edi, 8)?;
        a.dec(edx)?;
        a.jnz(again)?;
        for _ in 0..20 {
            a.call(NEXT as u64)?;
        }
        for i in 0..2 {
            let result = RESULTS + 8 * i;
            match helper {
                Helper::Dot => {
                    a.mov(eax, X)?;
                    a.mov(ecx, Y)?;
                    a.call(HELPER as u64)?;
                    a.fstp(qword_ptr(result))?;
                }
                Helper::Convert => {
                    a.call(GET as u64)?;
                    a.mov(ecx, result)?;
                    a.call(HELPER as u64)?;
                }
            }
            a.call(NEXT as u64)?;
        }
        a.ret()
    });
    let sum = b(|a| {
        let mut again = a.create_label();
        a.mov(ecx, 2)?;
        a.fldz()?;
        a.set_label(&mut again)?;
        for d in [0, 8, 16] {
            a.fld(qword_ptr(esi + d))?;
            a.fmul(qword_ptr(ebx + d))?;
            a.fadd_2(st0, st1)?;
            a.fst(qword_ptr(edi))?;
            a.fstp(st1)?;
        }
        a.add(esi, 24)?;
        a.add(ebx, 24)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fstp(st0)?;
        a.ret()
    });
    let next = b(|a| {
        a.add(ebp, 1)?;
        a.ret()
    });
    let get = b(|a| {
        a.fld(qword_ptr(VALUE))?;
        a.ret()
    });
    install_leaf(ctx, NEXT, next);
    install_leaf(ctx, GET, get);
    [
        install_leaf(ctx, CODE, caller),
        install_leaf(ctx, SUM, sum),
        install_leaf(ctx, HELPER, body(helper)),
    ]
}

/// The blocks of `caller` that end in a call of `pc`, and the address each goes on at.
fn calls(caller: &ir::Region, pc: u32) -> Vec<(&ir::Block, u32)> {
    let calls = caller.blocks.iter().filter_map(|b| {
        let Some(ir::Op::Call(c)) = b.ops.last() else {
            return None;
        };
        let target = b.ops.get(c.exit.pc as usize);
        matches!(target, Some(ir::Op::Const(t)) if *t == pc).then_some((b, c.exit.next))
    });
    calls.collect()
}

/// The caller's module, checked to be one where the two calls of HELPER are in blocks that leave
/// the x87 state in the CPU, and which has a frame for the registers of a leaf.
fn module(regions: &[ir::Region; 3]) -> String {
    let [caller, ..] = regions;
    let by_pc: HashMap<u32, &ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let (ll, _) = llvm::module_tc_linked(caller, &by_pc, &resolve, false, &Default::default());
    let sites = calls(caller, HELPER);
    assert_eq!(sites.len(), 2);
    for (block, _) in sites {
        let x87 = |op: &ir::Op| matches!(op, ir::Op::X87(_));
        assert!(!block.ops.iter().any(x87), "{:?}", block.ops);
    }
    let entry = ll
        .split_once(&format!("define i64 @t_{CODE:x}("))
        .unwrap()
        .1;
    // Only a function that keeps the state apart by blocks loads it on this path alone.
    let (primary, _) = entry
        .split_once("\nresume:\n")
        .unwrap_or_else(|| panic!("{ll}"));
    assert!(!primary.contains("%vin_fp"), "{ll}");
    // NEXT and GET aren't in the module, so this frame is for an x87 leaf.
    assert!(primary.contains("%leaf_regs = alloca"), "{ll}");
    for pc in [SUM, HELPER] {
        let inlined = format!("define internal i64 @t_{pc:x}(");
        assert!(ll.contains(&inlined), "{pc:#x} isn't inlined\n{ll}");
    }
    ll
}

/// Runs the caller from its start, from after the call of SUM (which its loop then calls once
/// more) and from after the first call of HELPER.
fn run(helper: Helper) {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let regions = install(&mut ctx, helper);
    let ll = module(&regions);
    let stubs = stubs(&BTreeSet::from([SUM, HELPER, NEXT, GET]));
    let Some(m) = load(&ll, &stubs, "accumulator_caller", &[CODE]) else {
        return;
    };
    let after = |pc| calls(&regions[0], pc)[0].1;
    const OLD: f64 = -9.0;
    for (entry, sums, first) in [
        (CODE, [TOTAL, TOTAL], true),
        (after(SUM), [OLD, TOTAL], true),
        (after(HELPER), [OLD, OLD], false),
    ] {
        // Rounding to nearest, then truncating.
        for (cw, integer) in [(0x027f, 11u64), (0x0e7f, 10)] {
            // The helper's result is on the stack when it returns.
            let depth = usize::from(!first && helper == Helper::Dot);
            check_linked_call(&mut ctx, &m, entry, DONE, |ctx| {
                for (i, (x, y)) in A.into_iter().zip(B).enumerate() {
                    ctx.memory.write::<f64>(DATA + 8 * i as u32, x);
                    ctx.memory.write::<f64>(DATA + 0x30 + 8 * i as u32, y);
                }
                ctx.memory.write::<f64>(VALUE, -10.75);
                for (at, x) in [(X, 1.5), (X + 8, -2.0), (Y, 4.0), (Y + 8, 0.25)] {
                    ctx.memory.write::<f64>(at, x);
                }
                for i in 0..2 {
                    ctx.memory.write::<u64>(RESULTS + 8 * i, 0);
                    ctx.memory.write::<f64>(TOTALS + 8 * i, OLD);
                }
                let r = &mut ctx.cpu.regs;
                (r.esp, r.edi, r.edx) = (STACK, TOTALS, 2);
                let f = &mut ctx.cpu.fpu;
                (f.st_top, f.control) = (8 - depth, cw);
                f.st[7] = 5.5;
            });
            // 1.5 * 4 - 2 * 0.25, or |-10.75| as an integer.
            let result = match helper {
                Helper::Dot => 5.5f64.to_bits(),
                Helper::Convert => integer,
            };
            let results = [0, 1].map(|i| ctx.memory.read::<u64>(RESULTS + 8 * i));
            let totals = [0, 1].map(|i| ctx.memory.read::<f64>(TOTALS + 8 * i));
            let stored = first || helper == Helper::Dot;
            let want = ([if stored { result } else { 0 }, result], sums, 8);
            let what = format!("{helper:?}, from {entry:#x}, control word {cw:#x}");
            assert_eq!((results, totals, ctx.cpu.fpu.st_top), want, "{what}");
        }
    }
}

#[test]
fn a_dot_product_called_beside_an_accumulator() {
    run(Helper::Dot);
}

#[test]
fn a_conversion_called_beside_an_accumulator() {
    run(Helper::Convert);
}

/// What goes wrong otherwise, with a leaf of at least three operations on doubles or one that pops
/// its argument and has three x87 windows: HELPER's copy gets registers of its own, whose TOP and
/// control word the block never loaded. This holds for the module, whatever undefined values do in a run.
#[test]
fn a_block_without_x87_code_has_no_x87_state_to_pass() {
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    for helper in [Helper::Dot, Helper::Convert] {
        let ll = module(&install(&mut ctx, helper));
        let private = ll
            .matches(&format!("@t_{HELPER:x}(ptr %leaf_regs,"))
            .count();
        // Or the calls are written in a way this doesn't look for.
        let ordinary = ll
            .matches(&format!(
                "= call i64 @t_{HELPER:x}(ptr %st, ptr %mem, i32 {HELPER})"
            ))
            .count();
        assert_eq!((private, ordinary), (0, 2), "{helper:?}\n{ll}");
    }
}
