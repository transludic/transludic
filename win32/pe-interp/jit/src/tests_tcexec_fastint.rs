//! An interrupt just before a call through the register ABI (`t_X_fast`, llvm_abi.rs), in a
//! function that divides 64 bits by 32 through inlined helpers (deusex-web issue 2938). The depth
//! check refuses the call and the function hands over its state: an x87 change made by an earlier
//! callee, TOP or the control word, must still be there. Compared with the interpreter and with
//! what FLD, FISTP, FLD1 and FLDCW leave (Intel SDM vol. 2).

use std::collections::BTreeSet;

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{
    CODE, DATA, SPAN, b, diff, init, install_leaf, interp_until, load_modules, out, stubs,
};
use crate::{ir, llvm};

const FIRST: u32 = CODE + SPAN;
const DIV: u32 = FIRST + SPAN;
const FAST: u32 = DIV + SPAN;
/// PC = 53 to nearest, which a function's fixed x87 slots are for, and PC = 64 chopped.
const NEAREST: u16 = 0x027f;
const CHOP: u16 = 0x0f7f;

/// Runs `first; DIV; DIV; FAST` with the interrupt arriving before FAST. The function pushes a
/// value before `first` or pops one after FAST. `loads`: `first` loads the other control word.
/// `top`: ST(0)'s slot at FAST, 8 for an empty stack.
fn check(name: &str, pushes: bool, loads: bool, top: usize, first: fn() -> Asm) {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let caller = b(move |a| {
        if pushes {
            a.fld(qword_ptr(esi))?;
        }
        a.call(FIRST as u64)?;
        a.call(DIV as u64)?;
        a.call(DIV as u64)?;
        a.call(FAST as u64)?;
        if !pushes {
            a.fstp(qword_ptr(edi + 8))?;
        }
        a.ret()
    });
    let divide = b(|a| {
        let mut done = a.create_label();
        a.test(esi, esi)?;
        a.jz(done)?;
        a.xor(edx, edx)?;
        a.div(ecx)?;
        a.mov(eax, dword_ptr(esi + 0x34))?;
        a.div(ecx)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    // Too long to inline.
    let fast = b(|a| {
        for _ in 0..120 {
            a.adc(eax, edx)?;
            a.adc(edx, eax)?;
        }
        a.ret()
    });
    let mut regions = [
        install_leaf(&mut ctx, CODE, caller),
        install_leaf(&mut ctx, FIRST, first()),
        install_leaf(&mut ctx, DIV, divide),
        install_leaf(&mut ctx, FAST, fast),
    ];
    // Not a function the module may call directly, or inline.
    regions[1].split = true;
    let next = regions[0]
        .blocks
        .iter()
        .find_map(|b| match b.ops.last()? {
            ir::Op::Call(c) if matches!(b.ops[c.exit.pc as usize], ir::Op::Const(FAST)) => {
                Some(c.exit.next)
            }
            _ => None,
        })
        .unwrap();
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    // The copy that keeps the x87 state in locals runs from the start: always with `exact`,
    // otherwise when the control word rules the fixed slots out.
    let mut wrong = Vec::new();
    for (exact, control) in [(true, NEAREST), (false, CHOP)] {
        let loaded = if control == CHOP { NEAREST } else { CHOP };
        let mut modules = regions
            .iter()
            .filter(|r| r.pc != FIRST)
            .map(|r| llvm::module_tc_linked(r, &by_pc, &resolve, exact, &plan).0)
            .collect::<Vec<_>>();
        let ll = &modules[0];
        assert!(ll.contains(&format!("@t_{FAST:x}_fast(")), "{name}\n{ll}");
        assert!(ll.contains("q = udiv i64 %b"), "{name}\n{ll}");
        // The interrupt: the limit drops to 0 as the return address is pushed.
        let push = format!("  store i32 {next}, ptr ");
        assert!(ll.contains(&push), "{name}\n{ll}");
        modules[0] = ll.replace(
            &push,
            &format!("  store atomic i32 0, ptr @tcir_max_depth monotonic, align 4\n{push}"),
        );
        // `first` runs in the interpreter.
        modules.push(stubs(&BTreeSet::from([FIRST])));
        let texts = modules.iter().map(String::as_str).collect::<Vec<_>>();
        let Some(m) = load_modules(&texts, name, &[CODE]) else {
            return;
        };
        let want = (top, if loads { loaded } else { control });
        let reset = |ctx: &mut Context| {
            init(ctx, 0);
            ctx.depth = 3;
            ctx.unwinding = false;
            (ctx.cpu.fpu.st_top, ctx.cpu.fpu.control) = (8, control);
            ctx.cpu.regs.ecx = 3;
            ctx.memory.write::<f64>(DATA, 2.75);
            ctx.memory.write::<u16>(DATA + 0x100, loaded);
        };
        reset(&mut ctx);
        assert_eq!(
            interp_until(&mut ctx, CODE, 1000, Some(FAST)).unwrap(),
            FAST
        );
        let oracle = out(&ctx, FAST);
        assert_eq!((ctx.cpu.fpu.st_top, ctx.cpu.fpu.control), want, "{name}");
        reset(&mut ctx);
        unsafe { *m.limit = u32::MAX };
        let at = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        assert_eq!((at, ctx.unwinding), (FAST, true), "{name}, exact {exact}");
        let got = (ctx.cpu.fpu.st_top, ctx.cpu.fpu.control);
        let bad = diff(&out(&ctx, at), &oracle, 0x8c5);
        if got != want || !bad.is_empty() {
            wrong.push(format!(
                "exact {exact}: TOP and control word {got:x?}, want {want:x?}; {bad:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{name}:\n{}", wrong.join("\n"));
}

/// `_ftol`'s FISTP pops the function's value.
#[test]
fn interrupt_before_a_fast_call_after_a_pop() {
    let first = || {
        b(|a| {
            a.fistp(dword_ptr(edi))?;
            a.ret()
        })
    };
    check("fast_after_a_pop", true, false, 8, first);
}

#[test]
fn interrupt_before_a_fast_call_after_fldcw() {
    let first = || {
        b(|a| {
            a.fldcw(word_ptr(edi))?;
            a.ret()
        })
    };
    check("fast_after_fldcw", true, true, 7, first);
}

/// The callee returns a value on the x87 stack, which the function stores after FAST.
#[test]
fn interrupt_before_a_fast_call_after_a_push() {
    let first = || {
        b(|a| {
            a.fld1()?;
            a.ret()
        })
    };
    check("fast_after_a_push", false, false, 7, first);
}
