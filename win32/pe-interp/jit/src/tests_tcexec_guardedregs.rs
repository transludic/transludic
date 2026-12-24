//! Registers an inlined helper leaves for its caller, where only part of the caller uses the x87
//! (deusex-web issue 2940). The part without x87 code calls a small leaf, F, whose registers stay
//! out of the CPU until an exit, and a guarded helper, G, which calls out on its slow path. What
//! both write must reach the CPU at the RET and at a call to another function. The expected values
//! are what the MOVs write (Intel SDM vol. 2B MOV); the rest is compared with the interpreter.

use std::collections::{BTreeSet, HashMap};

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, SPAN, assemble, b, blocks_of, check_linked_call, install_leaf, load_modules,
    stubs,
};
use crate::{front, ir, llvm};

const F: u32 = CODE + 0x1000;
const G: u32 = F + SPAN;
/// G's callee.
const OTHER: u32 = G + SPAN;
/// Returns a value on the x87 stack.
const LEAF: u32 = OTHER + SPAN;
/// Stores the registers it receives. The module knows nothing of it.
const ORDINARY: u32 = LEAF + SPAN;
/// The 128-block caller's jump table.
const TABLE: u32 = DATA + 0x400;

/// `caller`, and the functions it calls installed in `ctx`, by address.
fn callees(ctx: &mut Context) -> [ir::Region; 4] {
    let f = b(|a| {
        let mut done = a.create_label();
        a.mov(edx, 5)?;
        a.cmp(ecx, 200)?;
        a.jb(done)?;
        a.mov(edx, 6)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let g = b(|a| {
        let mut slow = a.create_label();
        a.test(ebp, ebp)?;
        a.jz(slow)?;
        a.mov(eax, dword_ptr(edi))?;
        a.ret()?;
        a.set_label(&mut slow)?;
        a.call(OTHER as u64)?;
        a.ret()
    });
    let other = b(|a| {
        a.mov(eax, 7)?;
        a.ret()
    });
    let leaf = b(|a| {
        a.fld1()?;
        a.ret()
    });
    let ordinary = b(|a| {
        a.mov(dword_ptr(edi + 0x10), eax)?;
        a.mov(dword_ptr(edi + 0x14), edx)?;
        a.mov(dword_ptr(edi + 0x18), ebx)?;
        a.ret()
    });
    install_leaf(ctx, ORDINARY, ordinary);
    [
        install_leaf(ctx, F, f),
        install_leaf(ctx, G, g),
        install_leaf(ctx, OTHER, other),
        install_leaf(ctx, LEAF, leaf),
    ]
}

/// The loop that calls both helpers, then RET, or the call that receives the registers.
fn calls(a: &mut CodeAssembler, ordinary: bool) -> Result<(), iced_x86::IcedError> {
    let mut again = a.create_label();
    a.set_label(&mut again)?;
    a.call(F as u64)?;
    a.call(G as u64)?;
    a.add(ebx, eax)?;
    a.dec(esi)?;
    a.jnz(again)?;
    if ordinary {
        a.call(ORDINARY as u64)?;
    }
    a.ret()
}

/// Compiles `caller` and runs it from its start with `index` in ECX: G's fast path, then its slow
/// one. `shape` checks the caller's module.
fn check(
    ctx: &mut Context,
    caller: &ir::Region,
    callees: &[ir::Region],
    index: u32,
    what: &str,
    exact: bool,
    shape: impl Fn(&str),
) {
    let by_pc: HashMap<u32, &ir::Region> = callees.iter().map(|r| (r.pc, r)).collect();
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let (ll, _) = llvm::module_tc_linked(caller, &by_pc, &resolve, exact, &Default::default());
    // F's registers stay out of the CPU, and G is inlined too.
    assert!(ll.contains("%leaf_regs = alloca"), "{what}\n{ll}");
    for pc in [F, G] {
        let inlined = format!("define internal i64 @t_{pc:x}(");
        assert!(ll.contains(&inlined), "{what}\n{ll}");
    }
    shape(&ll);
    // The helpers' own functions, for direct calls. A call through the runtime's entry is run by
    // the interpreter.
    let own = llvm::module_tc(&callees.iter().collect::<Vec<_>>(), &resolve);
    let stubs = stubs(&BTreeSet::from([F, G, OTHER, LEAF, ORDINARY]));
    let Some(m) = load_modules(&[&ll, &own, &stubs], "guarded_regs", &[CODE]) else {
        return;
    };
    for (fast, eax_want) in [(1, 0x1122_3344), (0, 7)] {
        check_linked_call(ctx, &m, CODE, DONE, |ctx| {
            let r = &mut ctx.cpu.regs;
            (r.eax, r.edx, r.ebx) = (0xaaaa_aaaa, 0xbbbb_bbbb, 0);
            (r.ecx, r.ebp, r.esi) = (index, fast, 1);
            // Room for LEAF's push.
            ctx.cpu.fpu.st_top = 8;
            ctx.memory.write::<u32>(DATA + 0x100, 0x1122_3344);
        });
        let r = &ctx.cpu.regs;
        let got = (r.eax, r.edx, r.ebx);
        assert_eq!(got, (eax_want, 5, eax_want), "{what}, fast {fast}");
        if what.ends_with("call") {
            let got = [0x110, 0x114, 0x118].map(|o| ctx.memory.read::<u32>(DATA + o));
            assert_eq!(got, [eax_want, 5, eax_want], "{what}, fast {fast}");
        }
    }
}

/// 24 compares, whose taken branches reach the x87 code through a call (e71daa6ec).
#[test]
fn inlined_helper_registers_in_an_integer_part() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let callees = callees(&mut ctx);
    for (end, ordinary) in [("a RET", false), ("a call", true)] {
        let code: Asm = b(move |a| {
            let mut float = a.create_label();
            for i in 0..24 {
                a.cmp(ecx, i)?;
                a.je(float)?;
            }
            calls(a, ordinary)?;
            a.set_label(&mut float)?;
            a.call(LEAF as u64)?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        });
        let caller = install_leaf(&mut ctx, CODE, code);
        for exact in [false, true] {
            let what = format!("exact {exact}, {end}");
            check(&mut ctx, &caller, &callees, 100, &what, exact, |ll| {
                let entry = ll.split_once("define i64 @t_1000(").unwrap().1;
                let (primary, _) = entry.split_once("resume:").unwrap();
                assert!(!primary.contains("%vin_fp"), "{what}\n{ll}");
            });
        }
    }
}

/// A switch of exactly 128 blocks: the fewest whose blocks each load their own x87 state, and the
/// most that G is inlined into (f067dcf6f).
#[test]
fn inlined_helper_registers_in_a_big_switch() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let callees = callees(&mut ctx);
    for (end, ordinary) in [("a RET", false), ("a call", true)] {
        // jmp [ecx*4+TABLE], arms that only return, the two calls, the x87 arm.
        let mut code = vec![0xff, 0x24, 0x8d];
        code.extend(TABLE.to_le_bytes());
        let returns = if ordinary { 120 } else { 121 };
        let mut arms = Vec::new();
        for _ in 0..returns {
            arms.push(CODE + code.len() as u32);
            code.push(0xc3);
        }
        let tail: [Asm; 2] = [
            b(move |a| calls(a, ordinary)),
            b(|a| {
                a.call(LEAF as u64)?;
                a.fstp(qword_ptr(edi + 8))?;
                a.ret()
            }),
        ];
        for body in &tail {
            let at = CODE + code.len() as u32;
            arms.push(at);
            let bytes = assemble(body, at, "arm");
            let end = bytes.iter().rposition(|&x| x == 0xc3).unwrap();
            code.extend(&bytes[..=end]);
        }
        for (n, &at) in arms.iter().enumerate() {
            ctx.memory.write::<u32>(TABLE + 4 * n as u32, at);
        }
        ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
        let blocks = blocks_of(&code, CODE, &arms);
        let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
        let formed = front::tcfn::form(CODE, &refs)
            .unwrap()
            .with_jumps([(CODE, arms.clone())].into());
        let caller = front::tcfn::lower(&formed).0;
        ir::verify(&caller).unwrap();
        llvm::tc_check(&caller).unwrap();
        assert_eq!((caller.blocks.len(), caller.entries.len()), (128, 128));
        for exact in [false, true] {
            let what = format!("switch, exact {exact}, {end}");
            check(&mut ctx, &caller, &callees, returns, &what, exact, |ll| {
                assert!(ll.contains("_vin_fpcc ="), "{what}\n{ll}");
            });
        }
    }
}
