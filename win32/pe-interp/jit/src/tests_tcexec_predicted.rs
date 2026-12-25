//! A call through a pointer whose targets a profile predicted (llvm_body.rs `call_predicted`):
//! the target is compared with each, and a predicted one is called by its body with the
//! registers in host registers, as a direct call is. Any other target goes through the
//! runtime. Compared with the interpreter on a hit, on both kinds of miss and at the depth
//! bound (deusex-web issue 3023).

use crate::tests_tcexec_body::{at, link_predicted, none};
use crate::tests_tcexec_fns::{CODE, DATA, DONE, b};
use iced_x86::code_asm::*;
use std::collections::HashMap;

/// The caller loads the target from memory, so only the prediction knows it. Function 1 is
/// predicted, 2 is lowered and isn't, 3 stayed in Rust mode.
#[test]
fn a_predicted_call_is_direct() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        a.mov(ebx, dword_ptr(DATA))?;
        a.push(ecx)?;
        a.call(ebx)?;
        a.add(eax, edx)?;
        a.pop(ecx)?;
        a.ret()
    });
    let predicted = b(|a| {
        a.add(edx, eax)?;
        a.xor(ah, dl)?;
        a.mov(esi, dword_ptr(esp + 4))?;
        a.ret()
    });
    let other = b(|a| {
        a.sub(edx, ecx)?;
        a.lea(edi, dword_ptr(edi + edx * 2 + 3))?;
        a.ret()
    });
    let rust = b(|a| {
        a.imul_2(edx, eax)?;
        a.ret()
    });
    let Some(mut l) = link_predicted(
        "body_predicted",
        vec![caller, predicted, other],
        vec![rust],
        &HashMap::new(),
        Default::default(),
        Some(&[CODE]),
        &[at(1)],
    ) else {
        return;
    };
    // One call of the predicted body, made in the caller.
    let direct = format!("@tr_{:x}(", at(1));
    let text = &l.text[0];
    let calls: Vec<&str> = (text.lines())
        .filter(|l| l.contains(" call ") && l.contains(&direct))
        .collect();
    assert_eq!(calls.len(), 1, "{text}");
    assert!(text.contains(&format!("i32 {}, label %", at(1))), "{text}");
    for target in [at(1), at(2), at(3)] {
        let to = move |ctx: &mut runtime::Context| ctx.memory.write::<u32>(DATA, target);
        l.run(DONE, to);
        // At the bound the call isn't made, whichever the target: the function is left at it.
        unsafe { *l.m.limit = 2 };
        l.run(target, to);
        unsafe { *l.m.limit = 9 };
    }
}

/// Recursion through a pointer: each level calls the predicted body, its own.
#[test]
fn predicted_recursion() {
    let _serial = crate::tests_exec::serial();
    let outer = b(|a| {
        a.mov(dword_ptr(DATA), at(1))?;
        a.call(at(1) as u64)?;
        a.test(eax, eax)?;
        a.ret()
    });
    let fib = b(|a| {
        let mut small = a.create_label();
        a.and(ecx, 7)?;
        a.cmp(ecx, 2)?;
        a.jb(small)?;
        a.push(ecx)?;
        a.dec(ecx)?;
        a.call(dword_ptr(DATA))?;
        a.mov(ecx, dword_ptr(esp))?;
        a.mov(dword_ptr(esp), eax)?;
        a.sub(ecx, 2)?;
        a.call(dword_ptr(DATA))?;
        a.pop(edx)?;
        a.add(eax, edx)?;
        a.ret()?;
        a.set_label(&mut small)?;
        a.mov(eax, ecx)?;
        a.ret()
    });
    let Some(mut l) = link_predicted(
        "body_predicted_recursion",
        vec![outer, fib],
        vec![],
        &HashMap::new(),
        Default::default(),
        Some(&[CODE]),
        &[at(1)],
    ) else {
        return;
    };
    // In the body for the function's start, one for each call.
    let direct = format!("@tr_{:x}(", at(1));
    let calls = (l.text[1].lines())
        .skip_while(|l| !(l.starts_with("define ") && l.contains(&direct)))
        .take_while(|l| *l != "}")
        .filter(|l| l.contains(" call ") && l.contains(&direct))
        .count();
    assert_eq!(calls, 2, "{}", l.text[1]);
    l.run(DONE, none);
    assert_eq!(l.ctx.depth, 2);
}

/// An unpredicted indirect call on x86-64 goes through the shared register-form `@tr_via` stub:
/// - Caller contains `@tr_via(` and no inline `@tcir_call(`.
/// - Cold miss falls back to `@tcir_call`.
/// - Warm primary IR slot (`fast_ir == 1`, `IR_FLAGS_CLEAR`) dispatches directly to `tr_X` in
///   register ABI with 0 `@tcir_call` crossings, preserving registers, stack, and depth.
/// - Depth bound refusal on a warm hit returns `EXIT_UNWIND` directly with 0 `@tcir_call` calls.
/// - `clear_func_cache()`, colliding PCs, and non-clear flag modes (`IR_FLAGS_KEEP` /
///   `IR_FLAGS_CLEAR_DF`) cleanly fall back to `@tcir_call`.
#[test]
fn unpredicted_indirect_uses_tr_via_fast_cache_and_fallbacks() {
    use crate::calls::X86_64;
    use crate::llvm;
    use crate::tests_tcexec_fns::{WVALS, check_linked_call, install_leaf, load_modules, stubs};
    use runtime::codemap::{IR_FLAGS_CLEAR, IR_FLAGS_CLEAR_DF, IR_FLAGS_KEEP};
    use runtime::{CPU, Context, FuncCacheSlot, Memory};
    use std::collections::BTreeSet;

    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        a.mov(ebx, dword_ptr(DATA))?;
        a.push(ecx)?;
        a.call(ebx)?;
        a.add(eax, edx)?;
        a.pop(ecx)?;
        a.ret()
    });
    let callee1 = b(|a| {
        a.add(edx, eax)?;
        a.xor(ah, dl)?;
        a.mov(esi, dword_ptr(esp + 4))?;
        a.ret()
    });
    let callee2 = b(|a| {
        a.sub(edx, ecx)?;
        a.lea(edi, dword_ptr(edi + edx * 2 + 3))?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = vec![
        install_leaf(&mut ctx, at(0), caller),
        install_leaf(&mut ctx, at(1), callee1),
        install_leaf(&mut ctx, at(2), callee2),
    ];
    let by_pc: HashMap<u32, &crate::ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(&X86_64);
    plan.return_flags([CODE].into());
    plan.read_flags(BTreeSet::new());
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let texts: Vec<String> = regions
        .iter()
        .map(|r| {
            llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                .1
                .expect("x86_64 body")
        })
        .collect();
    assert!(texts[0].contains("@tr_via("), "{}", texts[0]);
    assert!(!texts[0].contains("@tcir_call("), "{}", texts[0]);

    let export_bodies = format!(
        "{}{}@tcx_tr1 = dso_local constant ptr @tr_{:x}\n@tcx_tr2 = dso_local constant ptr @tr_{:x}\n",
        X86_64.declare(&format!("tr_{:x}", at(1))),
        X86_64.declare(&format!("tr_{:x}", at(2))),
        at(1),
        at(2)
    );
    let st = stubs(&BTreeSet::new());
    let mods: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        .chain([export_bodies.as_str(), st.as_str()])
        .collect();
    let Some(m) = load_modules(&mods, "body_tr_via_fast", &[CODE]) else {
        return;
    };
    let body1 = unsafe { *(m.dlsym_ptr("tcx_tr1") as *const *const u8) };
    let body2 = unsafe { *(m.dlsym_ptr("tcx_tr2") as *const *const u8) };
    assert!(!body1.is_null() && !body2.is_null());

    let slot_of = |pc: u32| {
        (pc.wrapping_mul(0x9E37_79B1) >> (32 - runtime::FUNC_CACHE.trailing_zeros())) as usize
    };
    let run_once = |ctx: &mut Context, target: u32, end: u32| {
        for (i, v) in WVALS.into_iter().take(4).enumerate() {
            check_linked_call(ctx, &m, CODE, end, |ctx| {
                let r = &mut ctx.cpu.regs;
                (r.eax, r.ecx, r.edx) = (v, WVALS[(i + 5) % 16], WVALS[(i + 11) % 16]);
                (r.ebx, r.ebp) = (v.rotate_left(9), !v);
                ctx.memory.write::<u32>(DATA, target);
            });
        }
    };

    // 1. Cold miss: empty func_cache falls back to @tcir_call.
    ctx.clear_func_cache();
    m.reset_extern_calls("tcir_call");
    run_once(&mut ctx, at(1), DONE);
    assert_eq!(m.extern_calls("tcir_call"), 4);

    // 2. Warm hit: primary IR body executes directly with 0 @tcir_call crossings.
    ctx.func_cache[slot_of(at(1))] = FuncCacheSlot::ir(at(1), body1, at(1), IR_FLAGS_CLEAR);
    ctx.func_cache[slot_of(at(2))] = FuncCacheSlot::ir(at(2), body2, at(2), IR_FLAGS_CLEAR);
    m.reset_extern_calls("tcir_call");
    run_once(&mut ctx, at(1), DONE);
    run_once(&mut ctx, at(2), DONE);
    assert_eq!(
        m.extern_calls("tcir_call"),
        0,
        "warm hits bypassed tcir_call"
    );
    assert_eq!(ctx.depth, 2);

    // 3. Depth bound refusal on warm hit leaves with EXIT_UNWIND and 0 @tcir_call calls.
    let limit = m.limit;
    unsafe { *limit = 2 };
    m.reset_extern_calls("tcir_call");
    run_once(&mut ctx, at(1), at(1));
    assert_eq!(m.extern_calls("tcir_call"), 0);
    unsafe { *limit = 9 };

    // 4. Non-fast flag modes (IR_FLAGS_KEEP, IR_FLAGS_CLEAR_DF) and colliding PCs fall back.
    for (pc, flags) in [
        (at(1), IR_FLAGS_KEEP),
        (at(1), IR_FLAGS_CLEAR_DF),
        (at(1) + 4, IR_FLAGS_CLEAR),
    ] {
        ctx.func_cache[slot_of(at(1))] = FuncCacheSlot::ir(pc, body1, pc, flags);
        m.reset_extern_calls("tcir_call");
        run_once(&mut ctx, at(1), DONE);
        assert_eq!(
            m.extern_calls("tcir_call"),
            4,
            "fallback for flags={flags} pc={pc:#x}"
        );
    }

    // 5. Invalidation via clear_func_cache() restores fallback cleanly.
    ctx.func_cache[slot_of(at(1))] = FuncCacheSlot::ir(at(1), body1, at(1), IR_FLAGS_CLEAR);
    ctx.clear_func_cache();
    m.reset_extern_calls("tcir_call");
    run_once(&mut ctx, at(1), DONE);
    assert_eq!(m.extern_calls("tcir_call"), 4);
}
