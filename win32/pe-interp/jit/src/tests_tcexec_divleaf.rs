//! A divide error (#DE) after an inlined leaf, with a register that only the leaf wrote and the
//! divide's own function just passes through (deusex-web issue 2444, codexrev11): the handler and
//! the code after it must see the leaf's value. ESI is that register, and the handler
//! (`DivMode::Resume`) writes 9 at ESI + 0x34, then goes on after the divide. Compared with the
//! interpreter and with where that write must land.

use std::collections::BTreeSet;

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::llvm;
use crate::tests_exec::Asm;
use crate::tests_tcexec::{DivMode, with_div_mode};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, SPAN, b, diff, init, install_leaf, interp_until, load, out, stubs,
};

const LEAF: u32 = CODE + SPAN;
/// What the leaf writes to ESI, which is DATA before.
const MOVED: u32 = DATA + 0x40;

/// One run: ECX, EDX and EBP at the start (iced has their names), how many divides fault, and
/// whether the handler writes at DATA + 0x34 and at MOVED + 0x34.
struct Run {
    c: u32,
    d: u32,
    frame: u32,
    faults: u32,
    at: [bool; 2],
    /// EAX and ESI at the end.
    end: Option<(u32, u32)>,
}

/// Link `caller` with `leaf` and make the `runs`. `private`: how many calls keep the leaf's
/// registers in a frame of their own.
fn check(name: &str, caller: Asm, leaf: Asm, private: usize, runs: &[Run]) {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let regions = [
        install_leaf(&mut ctx, CODE, caller),
        install_leaf(&mut ctx, LEAF, leaf),
    ];
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let ll = llvm::module_tc_linked(&regions[0], &by_pc, &resolve, false, &plan).0;
    assert!(
        ll.contains(&format!("define internal i64 @t_{LEAF:x}")),
        "{name}: the leaf isn't inlined\n{ll}"
    );
    assert_eq!(
        ll.matches(&format!("(ptr %leaf_regs, ptr %mem, i32 {LEAF}"))
            .count(),
        private,
        "{name}\n{ll}"
    );
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), name, &[CODE]) else {
        return;
    };
    unsafe { *m.limit = 4 };
    for (n, run) in runs.iter().enumerate() {
        let reset = |ctx: &mut Context| {
            init(ctx, 0);
            ctx.cpu.fpu.control = 0x027f;
            ctx.depth = 3;
            ctx.unwinding = false;
            let r = &mut ctx.cpu.regs;
            (r.eax, r.ecx, r.edx, r.ebp) = (100, run.c, run.d, run.frame);
            r.edi = 1;
            ctx.memory.write::<f64>(DATA + 8, 0.125);
        };
        let slots = [DATA + 0x34, MOVED + 0x34];
        reset(&mut ctx);
        let before = slots.map(|a| ctx.memory.read::<u32>(a));
        assert!(!before.contains(&9));
        let faults = with_div_mode(DivMode::Resume, || {
            let to = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
            assert_eq!(to, DONE, "{name}, run {n}");
        });
        assert_eq!(faults, run.faults, "{name}, run {n}: divide errors");
        let got = out(&ctx, DONE);
        for ((a, old), written) in slots.into_iter().zip(before).zip(run.at) {
            let want = if written { 9 } else { old };
            assert_eq!(ctx.memory.read::<u32>(a), want, "{name}, run {n}: [{a:#x}]");
        }
        if let Some(end) = run.end {
            let r = &ctx.cpu.regs;
            assert_eq!((r.eax, r.esi), end, "{name}, run {n}: eax, esi");
        }
        reset(&mut ctx);
        with_div_mode(DivMode::Resume, || {
            assert_eq!(
                interp_until(&mut ctx, CODE, 1000, Some(DONE)).unwrap(),
                DONE
            );
        });
        let bad = diff(&got, &out(&ctx, DONE), !0);
        assert!(bad.is_empty(), "{name}, run {n}: {bad:?}");
    }
}

/// Writes ESI: always, or only if EDX isn't 0.
fn integer_leaf(always: bool) -> Asm {
    b(move |a| {
        let mut skip = a.create_label();
        if !always {
            a.test(edx, edx)?;
            a.jz(skip)?;
        }
        a.mov(esi, MOVED)?;
        a.set_label(&mut skip)?;
        a.ret()
    })
}

#[test]
fn divide_error_after_an_integer_leaf() {
    // The idiv is 6 bytes in, after the call and cdq: the handler's eax (tests_tcexec.rs).
    const FAULT: u32 = 0x600d_0000 | (CODE + 6);
    for always in [true, false] {
        let caller = b(|a| {
            a.call(LEAF as u64)?;
            a.cdq()?;
            a.idiv(ecx)?;
            a.add(eax, esi)?;
            a.ret()
        });
        let mut runs = Vec::new();
        for d in [0, 1] {
            let moved = always || d == 1;
            let at = if moved { MOVED } else { DATA };
            let run = |c, faults, end| Run {
                c,
                d,
                frame: 0,
                faults,
                at: [faults == 1 && !moved, faults == 1 && moved],
                end: Some((end, at)),
            };
            runs.push(run(0, 1, FAULT + at));
            runs.push(run(7, 0, 14 + at));
        }
        check(
            "divide_error_after_an_integer_leaf",
            caller,
            integer_leaf(always),
            0,
            &runs,
        );
    }
}

/// Pops ST(0), and writes 1 to EAX and MOVED to ESI. With `bit`, ESI only if that register is odd.
fn x87_leaf(bit: Option<AsmRegister32>) -> Asm {
    b(move |a| {
        let mut keep = a.create_label();
        let mut skip = a.create_label();
        a.fld(st0)?;
        a.fadd(qword_ptr(DATA + 8))?;
        a.fistp(qword_ptr(DATA + 32))?;
        a.mov(eax, dword_ptr(DATA + 32))?;
        // Not here (EDI is 1): a leaf of three x87 windows gets a private frame.
        a.test(edi, edi)?;
        a.jnz(keep)?;
        a.fchs()?;
        a.set_label(&mut keep)?;
        if let Some(r) = bit {
            a.test(r, 1)?;
            a.jz(skip)?;
        }
        a.mov(esi, MOVED)?;
        a.set_label(&mut skip)?;
        a.fstp(qword_ptr(DATA + 24))?;
        a.ret()
    })
}

/// A caller and leaf like tc_x87_leaf_divide's. Its calls keep the leaf's registers in a frame of
/// their own until something needs them in the CPU: here the leaf writes ESI as well.
#[test]
fn divide_error_after_a_private_leaf() {
    for always in [true, false] {
        let caller = b(|a| {
            let mut again = a.create_label();
            let mut next = a.create_label();
            a.fld1()?;
            a.set_label(&mut again)?;
            a.fld1()?;
            a.call(LEAF as u64)?;
            a.xor(edx, edx)?;
            a.div(ebp)?;
            a.xor(edx, edx)?;
            a.div(ebp)?;
            a.jmp(next)?;
            a.set_label(&mut next)?;
            a.fadd(qword_ptr(DATA + 8))?;
            a.fld1()?;
            a.call(LEAF as u64)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(qword_ptr(DATA + 16))?;
            a.ret()
        });
        // Or the loop's last trip only.
        let leaf = x87_leaf((!always).then_some(ecx));
        let run = |c, frame, faults, at| Run {
            c,
            d: 0,
            frame,
            faults,
            at,
            end: None,
        };
        let runs = [
            run(1, 0, 2, [false, true]),
            run(2, 0, 4, [!always, true]),
            run(2, 3, 0, [false, false]),
        ];
        check("divide_error_after_a_private_leaf", caller, leaf, 2, &runs);
    }
}

/// The same leaf, then one divide right before the return, which stores only what the CPU doesn't
/// have yet (llvm_div.rs `resumed_registers`). ESI must be in the CPU by then, so no call keeps the
/// leaf's registers in a frame: only a function with fixed x87 slots does that for an x87 leaf, and
/// llvm_x87.rs `divide_resume` gives none to one whose block returns after a divide.
#[test]
fn divide_error_before_the_return_after_an_x87_leaf() {
    const NAME: &str = "divide_error_before_the_return_after_an_x87_leaf";
    // The div is 33 bytes in: the handler's eax (tests_tcexec.rs).
    const FAULT: u32 = 0x600d_0000 | (CODE + 33);
    for always in [true, false] {
        let caller = b(|a| {
            let mut again = a.create_label();
            a.fld1()?;
            a.set_label(&mut again)?;
            a.fld1()?;
            a.call(LEAF as u64)?;
            a.fadd(qword_ptr(DATA + 8))?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(qword_ptr(DATA + 16))?;
            a.fld1()?;
            a.call(LEAF as u64)?;
            a.xor(edx, edx)?;
            a.div(ebp)?;
            a.ret()
        });
        let mut runs = Vec::new();
        for d in [0, 1] {
            let moved = always || d == 1;
            let at = if moved { MOVED } else { DATA };
            let run = |frame, faults, quotient| Run {
                c: 2,
                d,
                frame,
                faults,
                at: [faults == 1 && !moved, faults == 1 && moved],
                end: Some((quotient, at)),
            };
            runs.push(run(0, 1, FAULT));
            // The leaf's 1 by 3.
            runs.push(run(3, 0, 0));
        }
        let leaf = x87_leaf((!always).then_some(edx));
        check(NAME, caller, leaf, 0, &runs);
    }
}
