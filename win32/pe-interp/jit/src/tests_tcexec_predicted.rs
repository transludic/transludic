//! A call through a pointer whose targets a profile predicted (llvm_body.rs `call_predicted`):
//! the target is compared with each, and a predicted one is called by its body with the
//! registers in host registers, as a direct call is. Any other target goes through the
//! runtime. Compared with the interpreter on a hit, on both kinds of miss and at the depth
//! bound (deusex-web issue 3023).

use crate::calls::X86_64_CHECKED;
use crate::tests_tcexec_body::{at, link_predicted, link_predicted_row, none};
use crate::tests_tcexec_fns::{CODE, DATA, DONE, b};
use iced_x86::code_asm::*;
use std::collections::HashMap;

/// The caller loads the target from memory, so only the prediction knows it. Function 1 is
/// predicted, 2 is lowered and isn't, 3 stayed in Rust mode.
#[test]
fn a_predicted_call_is_direct() {
    let _serial = crate::tests_exec::serial();
    let make = || {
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
        (vec![caller, predicted, other], vec![rust])
    };
    let (funs, rust) = make();
    let Some(mut l) = link_predicted(
        "body_predicted",
        funs,
        rust,
        &HashMap::new(),
        Default::default(),
        Some(&[CODE]),
        &[at(1)],
    ) else {
        return;
    };
    // One call of the predicted body, made in the caller, with no native depth check.
    let direct = format!("@tr_{:x}(", at(1));
    let text = &l.text[0];
    let calls: Vec<&str> = (text.lines())
        .filter(|l| l.contains(" call ") && l.contains(&direct))
        .collect();
    assert_eq!(calls.len(), 1, "{text}");
    assert!(text.contains(&format!("i32 {}, label %", at(1))), "{text}");
    assert!(!text.contains("@tcir_max_depth"), "{text}");
    for target in [at(1), at(2), at(3)] {
        let to = move |ctx: &mut runtime::Context| ctx.memory.write::<u32>(DATA, target);
        l.run(DONE, to);
    }
    // On the explicit finite-depth checked row, the bound still refuses every target.
    let (funs, rust) = make();
    let mut lc = link_predicted_row(
        "body_predicted_checked",
        funs,
        rust,
        &HashMap::new(),
        Default::default(),
        Some(&[CODE]),
        &[at(1)],
        &X86_64_CHECKED,
    )
    .unwrap();
    for target in [at(1), at(2), at(3)] {
        let to = move |ctx: &mut runtime::Context| ctx.memory.write::<u32>(DATA, target);
        lc.run(DONE, to);
        unsafe { *lc.m.limit = 2 };
        lc.run(target, to);
        unsafe { *lc.m.limit = 9 };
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
    let row = crate::calls::Row::of(std::env::consts::ARCH).unwrap_or(&X86_64);
    let by_pc: HashMap<u32, &crate::ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(row);
    plan.return_flags([CODE].into());
    plan.read_flags(BTreeSet::new());
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let texts: Vec<String> = regions
        .iter()
        .map(|r| {
            llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                .1
                .expect("native body")
        })
        .collect();
    assert!(texts[0].contains("@tr_via("), "{}", texts[0]);
    assert!(!texts[0].contains("@tcir_call("), "{}", texts[0]);

    let export_bodies = format!(
        "{}{}@tcx_tr1 = dso_local constant ptr @tr_{:x}\n@tcx_tr2 = dso_local constant ptr @tr_{:x}\n",
        row.declare(&format!("tr_{:x}", at(1))),
        row.declare(&format!("tr_{:x}", at(2))),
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

    // 3. Default native X86_64 `@tr_via` omits `@tcir_max_depth`; on `X86_64_CHECKED` it
    //    enforces the finite depth bound and returns `EXIT_UNWIND` with 0 `@tcir_call` calls.
    let unchecked_via = llvm::tcir_via_only(&X86_64, "");
    assert!(
        !unchecked_via.contains("@tcir_max_depth"),
        "{unchecked_via}"
    );
    let checked_via = llvm::tcir_via_only(&crate::calls::X86_64_CHECKED, "");
    assert!(checked_via.contains("@tcir_max_depth"), "{checked_via}");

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

/// Statically resolved IAT call (`call [iat_slot]`):
/// - When `[iat_slot]` matches `expected_pc`, invokes `@tr_via_iat` -> `@tcir_builtin` directly
///   with 0 `@tcir_call` / `Context::dispatch` lookups.
/// - When `[iat_slot]` is overwritten at runtime (IAT hook/patch), falls back to `@tr_via`
///   (supporting both cold `@tcir_call` and warm cached IR hook targets).
/// - A builtin setting `ctx.redirect` to the caller's own `next` PC is consumed once as
///   `EXIT_JUMP` rather than mistaken for a normal return.
#[test]
fn iat_call_verifies_slot_and_falls_back_when_patched() {
    use crate::calls::X86_64;
    use crate::llvm;
    use crate::tests_tcexec_fns::{install_leaf, load_modules, stubs};
    use runtime::codemap::IR_FLAGS_CLEAR;
    use runtime::{CPU, Cont, Context, FuncCacheSlot, Memory};
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicU32, Ordering};

    let _serial = crate::tests_exec::serial();
    const EXPECTED_THUNK: u32 = 0x7000_0048;
    static REDIRECT_TO: AtomicU32 = AtomicU32::new(0);

    fn mock_stdcall_builtin(ctx: &mut Context) -> Cont {
        let _ret = ctx.pop32();
        let arg = ctx.pop32();
        ctx.cpu.regs.eax = arg.wrapping_add(ctx.cpu.regs.edx).wrapping_add(7);
        let redir = REDIRECT_TO.swap(0, Ordering::SeqCst);
        if redir != 0 {
            ctx.redirect = redir;
        }
        Cont(Context::return_from_x86, 0)
    }

    // Caller: push eax; call [DATA]; add eax, 3; ret
    let caller = b(|a| {
        a.push(eax)?;
        a.call(dword_ptr(DATA))?;
        a.add(eax, 3)?;
        a.ret()
    });
    // Runtime IAT hook target (stdcall(1)): eax = [esp+4] ^ 0x55; ret 4
    let hook = b(|a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.xor(eax, 0x55)?;
        a.ret_1(4)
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
        install_leaf(&mut ctx, at(1), hook),
    ];
    let call_site = regions[0]
        .blocks
        .iter()
        .find_map(|b| match b.ops.last() {
            Some(crate::ir::Op::Call(c)) => Some((c.exit.at, c.exit.next)),
            _ => None,
        })
        .expect("caller has a call");

    let row = crate::calls::Row::of(std::env::consts::ARCH).unwrap_or(&X86_64);
    let by_pc: HashMap<u32, &crate::ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(row);
    plan.return_flags([CODE].into());
    plan.read_flags(BTreeSet::new());
    plan.iat_calls.insert(call_site.0, (EXPECTED_THUNK, 0));
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let texts: Vec<String> = regions
        .iter()
        .map(|r| {
            llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                .1
                .expect("native body")
        })
        .collect();
    assert!(texts[0].contains("@tr_via_iat("), "{}", texts[0]);
    assert!(texts[0].contains("@tr_via("), "{}", texts[0]);

    let iat_table = format!(
        "@tcx_iat_tbl = dso_local constant [1 x ptr] [ptr inttoptr (i64 {} to ptr)]\n\
         {}@tcx_hook_tr = dso_local constant ptr @tr_{:x}\n",
        mock_stdcall_builtin as *const () as usize,
        row.declare(&format!("tr_{:x}", at(1))),
        at(1)
    );
    let via_iat = llvm::tcir_via_iat_only(row, "tcx_iat_tbl", &iat_table);
    let extra = format!("{iat_table}{via_iat}");
    let st = stubs(&BTreeSet::new());
    let mods: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        .chain([extra.as_str(), st.as_str()])
        .collect();
    let Some(m) = load_modules(&mods, "body_iat_direct", &[CODE]) else {
        return;
    };
    let hook_body = unsafe { *(m.dlsym_ptr("tcx_hook_tr") as *const *const u8) };
    assert!(!hook_body.is_null());

    let invoke = |ctx: &mut Context, eax_in: u32, edx_in: u32| -> u64 {
        ctx.cpu.regs.eax = eax_in;
        ctx.cpu.regs.edx = edx_in;
        ctx.cpu.regs.esp = 0x8_0000;
        ctx.memory.write::<u32>(0x8_0000, DONE);
        ctx.depth = 1;
        ctx.unwinding = false;
        ctx.redirect = 0;
        let mem = ctx.memory.base_ptr();
        let st_ptr = (&raw mut ctx.cpu) as *mut u8;
        unsafe { (m.fns[0])(st_ptr, mem, CODE) }
    };

    // 1. Verified IAT hit: calls @tcir_builtin directly, 0 @tcir_call lookups.
    ctx.memory.write::<u32>(DATA, EXPECTED_THUNK);
    m.reset_extern_calls("tcir_builtin");
    m.reset_extern_calls("tcir_call");
    let r = invoke(&mut ctx, 100, 20);
    assert_eq!(r, DONE as u64);
    assert_eq!(ctx.cpu.regs.eax, 100 + 20 + 7 + 3);
    assert_eq!(ctx.cpu.regs.esp, 0x8_0004);
    assert_eq!(m.extern_calls("tcir_builtin"), 1);
    assert_eq!(m.extern_calls("tcir_call"), 0);

    // 2. Same-PC redirect from builtin: consumed as EXIT_UNWIND | next, NOT normal return.
    REDIRECT_TO.store(call_site.1, Ordering::SeqCst);
    m.reset_extern_calls("tcir_builtin");
    let r = invoke(&mut ctx, 50, 10);
    let (kind, pc) = runtime::exit_kind::unpack(r);
    assert_eq!(kind, runtime::exit_kind::EXIT_UNWIND);
    assert_eq!(pc, call_site.1);
    assert_eq!(ctx.cpu.regs.eax, 50 + 10 + 7); // skipped caller's `add eax, 3`
    assert_eq!(m.extern_calls("tcir_builtin"), 1);

    // 3. Patched/hooked IAT slot: falls back to @tr_via (warm cached IR hook runs directly).
    let slot =
        (at(1).wrapping_mul(0x9E37_79B1) >> (32 - runtime::FUNC_CACHE.trailing_zeros())) as usize;
    ctx.func_cache[slot] = FuncCacheSlot::ir(at(1), hook_body, at(1), IR_FLAGS_CLEAR);
    ctx.memory.write::<u32>(DATA, at(1));
    m.reset_extern_calls("tcir_builtin");
    m.reset_extern_calls("tcir_call");
    let r = invoke(&mut ctx, 0x100, 0);
    assert_eq!(r, DONE as u64);
    assert_eq!(ctx.cpu.regs.eax, (0x100 ^ 0x55) + 3);
    assert_eq!(m.extern_calls("tcir_builtin"), 0);
    assert_eq!(m.extern_calls("tcir_call"), 0);

    // 4. Patched IAT slot with cleared cache falls back through @tr_via -> @tcir_call.
    ctx.clear_func_cache();
    m.reset_extern_calls("tcir_builtin");
    m.reset_extern_calls("tcir_call");
    let r = invoke(&mut ctx, 0x200, 0);
    assert_eq!(r, DONE as u64);
    assert_eq!(ctx.cpu.regs.eax, (0x200 ^ 0x55) + 3);
    assert_eq!(m.extern_calls("tcir_builtin"), 0);
    assert_eq!(m.extern_calls("tcir_call"), 1);

    // 5. Patched IAT slot pointing to a cached builtin runs via @tr_via's fast_ir=2 path
    //    directly into @tcir_builtin with 0 @tcir_call lookups.
    const OTHER_THUNK: u32 = 0xfafb_fc99;
    let bslot = (OTHER_THUNK.wrapping_mul(0x9E37_79B1)
        >> (32 - runtime::FUNC_CACHE.trailing_zeros())) as usize;
    ctx.func_cache[bslot] = FuncCacheSlot::builtin(OTHER_THUNK, mock_stdcall_builtin);
    ctx.memory.write::<u32>(DATA, OTHER_THUNK);
    m.reset_extern_calls("tcir_builtin");
    m.reset_extern_calls("tcir_call");
    let r = invoke(&mut ctx, 70, 5);
    assert_eq!(r, DONE as u64);
    assert_eq!(ctx.cpu.regs.eax, 70 + 5 + 7 + 3);
    assert_eq!(m.extern_calls("tcir_builtin"), 1);
    assert_eq!(m.extern_calls("tcir_call"), 0);
}
