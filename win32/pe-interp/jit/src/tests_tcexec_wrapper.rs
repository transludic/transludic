//! An inlined wrapper that passes its stack arguments on (llvm_leaf.rs stack_arguments), whose
//! callee then changes them: its own copies and the wrapper's. The callee owns that memory, so
//! what the caller and the wrapper read back afterwards is what it wrote, not what they pushed.

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::llvm;
use crate::tests_tcexec_fns::{
    CODE, SPAN, STACK, assemble, b, diff, init, interp_until, load, lower_leaf, out, stubs,
};

const WRAP: u32 = CODE + SPAN;
const INNER: u32 = WRAP + SPAN;

/// With one call the wrapper is the head of a chain, which may take the callee in too; with two
/// it is inlined for its forwarded arguments alone (llvm_leaf.rs stack_arguments).
fn changed_arguments(name: &str, stdcall: bool, calls: usize) {
    let _serial = crate::tests_exec::serial();
    let caller = b(move |a| {
        for _ in 0..calls {
            for n in [4, 3, 2, 1] {
                a.push(n)?;
            }
            a.call(WRAP as u64)?;
            a.pop(eax)?;
            a.pop(ebx)?;
            a.pop(ecx)?;
            a.pop(edx)?;
        }
        a.ret()
    });
    let wrapper = b(move |a| {
        for _ in 0..4 {
            a.mov(eax, dword_ptr(esp + 16))?;
            a.push(eax)?;
        }
        a.call(INNER as u64)?;
        if !stdcall {
            a.mov(esi, dword_ptr(esp))?;
            a.add(esp, 16)?;
        }
        a.ret()
    });
    let inner = b(move |a| {
        // Its own first argument, then the wrapper's.
        a.mov(dword_ptr(esp + 4), 0x66)?;
        a.mov(dword_ptr(esp + 24), 0x55)?;
        if stdcall { a.ret_1(16) } else { a.ret() }
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    for (pc, body) in [(CODE, &caller), (WRAP, &wrapper), (INNER, &inner)] {
        for (i, byte) in assemble(body, pc, name).into_iter().enumerate() {
            ctx.memory.write::<u8>(pc + i as u32, byte);
        }
    }
    let root = lower_leaf(CODE, caller);
    let wrapper = lower_leaf(WRAP, wrapper);
    let child = lower_leaf(INNER, inner);
    let ll = llvm::module_tc_linked(
        &root,
        &[(WRAP, &wrapper), (INNER, &child)].into(),
        &|pc| Some(format!("tcc_{pc:x}")),
        &Default::default(),
    )
    .0;
    assert!(ll.contains("define internal i64 @t_1200("), "not inlined");
    if calls == 2 {
        assert!(!ll.contains("define internal i64 @t_1400("), "a chain");
    }
    // The callee runs in the interpreter, as in tc_inline_stack_arguments.
    let stubs = stubs(&[INNER].into())
        + &format!(
            r#"
define i64 @t_1400(ptr %st, ptr %mem, i32 %pc) {{
  %ret = call i32 @tcc_1400(ptr %st, i32 %pc)
  %wide = zext i32 %ret to i64
  %r = or i64 %wide, {}
  ret i64 %r
}}
"#,
            (crate::ir::EXIT_RET as u64) << 32
        );
    let Some(m) = load(&ll, &stubs, name, &[CODE]) else {
        return;
    };
    unsafe { *m.limit = 5 };
    for k in 0..16 {
        let reset = |ctx: &mut Context| {
            init(ctx, k);
            ctx.depth = 3;
            ctx.unwinding = false;
        };
        reset(&mut ctx);
        let want_esi = if stdcall { ctx.cpu.regs.esi } else { 0x66 };
        let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        let got = out(&ctx, ret);
        reset(&mut ctx);
        let ret = interp_until(&mut ctx, CODE, 1000, None).unwrap();
        let want = out(&ctx, ret);
        // The values a CPU gives, for the interpreter too.
        for (who, end) in [("compiled", &got), ("interpreter", &want)] {
            // By number: eax, ebx, ecx, edx, esi, esp.
            let r = [0, 3, 1, 2, 4, 6].map(|n| end.regs[n]);
            assert_eq!(r, [0x55, 2, 3, 4, want_esi, STACK + 4], "{who}, run {k}");
        }
        let bad = diff(&got, &want, !0);
        assert!(bad.is_empty(), "run {k}: {bad:?}");
    }
}

#[test]
fn inlined_cdecl_wrapper_rereads_changed_arguments() {
    for calls in [1, 2] {
        changed_arguments(
            "inlined_cdecl_wrapper_rereads_changed_arguments",
            false,
            calls,
        );
    }
}

#[test]
fn inlined_wrapper_of_a_stdcall_callee() {
    for calls in [1, 2] {
        changed_arguments("inlined_wrapper_of_a_stdcall_callee", true, calls);
    }
}
