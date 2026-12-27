//! Execution tests for `TC_HOOK` (`Region::hooked` + `tcir_entry_hook`) in both portable (`@t_X`)
//! and native register-call (`@tr_X` / `@tm_X` / `@tr_via`) compiled code, plus wasm32 IR checks.

use crate::calls::{Row, WASM32, X86_64};
use crate::ir::Region;
use crate::llvm;
use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, Loaded, STACK, b, install_leaf, load_modules_folded, stubs,
};
use iced_x86::code_asm::*;
use runtime::{CPU, CodeMap, Context, Memory};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};

type TFn = unsafe extern "C-unwind" fn(*mut u8, *mut u8, u32) -> u64;

/// Build and compile a set of regions in BOTH portable (`@t_X`) and native register-body (`@tr_X`)
/// forms. `hooked_idx` names which function indices have `Region::hooked = true`.
struct HookBundle {
    ctx: Context,
    pcs: Vec<u32>,
    entries: Vec<Vec<u32>>,
    portable: Loaded,
    native: Loaded,
    portable_ir: Vec<String>,
    native_ir: Vec<String>,
    wasm_ir: Vec<String>,
}

fn build_bundle(
    name: &str,
    base_pc: u32,
    funs: Vec<Asm>,
    hooked_idx: &[usize],
) -> Option<HookBundle> {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    let mut regions: Vec<Region> = Vec::with_capacity(funs.len());
    let mut pcs: Vec<u32> = Vec::with_capacity(funs.len());
    for (k, f) in funs.into_iter().enumerate() {
        let pc = base_pc + (k as u32) * 0x100;
        let mut r = install_leaf(&mut ctx, pc, f);
        if hooked_idx.contains(&k) {
            r.hooked = true;
        }
        pcs.push(pc);
        regions.push(r);
    }

    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    let host_row = Row::of(std::env::consts::ARCH).unwrap_or(&X86_64);
    plan.registers = Some(host_row);
    let normal = llvm::prove_normal_returns(regions.iter());
    plan.bodies.normal_ret = Some(normal);

    // Owner lookup maps any instruction address inside function k to pcs[k].
    let pcs_ref = &pcs;
    let resolve = |pc: u32| -> Option<String> {
        let owner = pcs_ref
            .iter()
            .copied()
            .rfind(|&start| pc >= start && pc < start + 0x100)?;
        Some(format!("tcc_{owner:x}"))
    };

    let mut portable_ir = Vec::with_capacity(regions.len());
    let mut native_ir = Vec::with_capacity(regions.len());
    let mut wasm_ir = Vec::with_capacity(regions.len());
    for r in &regions {
        let (p, n) = llvm::module_tc_linked(r, &by_pc, &resolve, &plan);
        portable_ir.push(p);
        native_ir.push(n.expect("native register body"));
        wasm_ir.push(llvm::module_tc_body(r, &by_pc, &resolve, &plan, &WASM32));
    }

    let wasm_refs: Vec<&str> = wasm_ir.iter().map(String::as_str).collect();
    crate::tests_tcgeneric::check_loaded(&format!("{name}_wasm"), &wasm_refs);

    let callees: BTreeSet<u32> = pcs.iter().copied().collect();
    let stubs_ll = stubs(&callees);
    let p_mods: Vec<&str> = portable_ir
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(stubs_ll.as_str()))
        .collect();
    let n_mods: Vec<&str> = native_ir
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(stubs_ll.as_str()))
        .collect();

    let portable = load_modules_folded(&p_mods, &format!("{name}_p"), &pcs, false)?;
    let native = load_modules_folded(&n_mods, &format!("{name}_n"), &pcs, false)?;

    let entries: Vec<Vec<u32>> = regions
        .iter()
        .map(|r| r.entries.iter().map(|&(pc, _)| pc).collect())
        .collect();
    Some(HookBundle {
        ctx,
        pcs,
        entries,
        portable,
        native,
        portable_ir,
        native_ir,
        wasm_ir,
    })
}

// Dispatch table for test-compiled functions: installs `pcs[0..N]` into `ctx.funcs` so
// `ctx.dispatch`, indirect calls (`@tr_via` -> `@tcir_call`), `tcc_X`, and `run_translated` all
// enter the compiled `.so` functions (not the interpreter!).
thread_local! {
    static ACTIVE_FNS: std::cell::RefCell<Vec<(u32, TFn)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn dispatch_slot(idx: usize, ctx: &mut Context, entry: u32) -> u32 {
    let (base, f) = ACTIVE_FNS.with(|t| t.borrow()[idx]);
    runtime::tcir::enter(ctx, entry, base, f)
}

fn slot0(ctx: &mut Context, entry: u32) -> u32 {
    dispatch_slot(0, ctx, entry)
}
fn slot1(ctx: &mut Context, entry: u32) -> u32 {
    dispatch_slot(1, ctx, entry)
}
fn slot2(ctx: &mut Context, entry: u32) -> u32 {
    dispatch_slot(2, ctx, entry)
}
fn slot3(ctx: &mut Context, entry: u32) -> u32 {
    dispatch_slot(3, ctx, entry)
}
fn slot4(ctx: &mut Context, entry: u32) -> u32 {
    dispatch_slot(4, ctx, entry)
}

const SLOTS: [runtime::FuncFn; 5] = [slot0, slot1, slot2, slot3, slot4];

fn install_compiled_funcs(ctx: &mut Context, pcs: &[u32], loaded: &Loaded) {
    assert!(pcs.len() <= SLOTS.len());
    ACTIVE_FNS.with(|t| {
        let mut t = t.borrow_mut();
        t.clear();
        for (&pc, &f) in pcs.iter().zip(&loaded.fns) {
            t.push((pc, f));
        }
    });
    let entries: Vec<(u32, runtime::FuncFn)> = pcs
        .iter()
        .enumerate()
        .map(|(i, &pc)| (pc, SLOTS[i]))
        .collect();
    ctx.funcs = CodeMap::made(&entries);
}

fn reset_ctx(ctx: &mut Context) {
    ctx.cpu = CPU::default();
    ctx.cpu.regs.esp = STACK;
    ctx.depth = 0;
    ctx.unwinding = false;
    ctx.terminating = false;
    ctx.memory.write::<u32>(STACK, DONE);
    ctx.memory.write::<u32>(DATA, 0);
}

/// Direct call, indirect call (cold + warm), and tail call to a hooked function all execute the
/// lifted replacement, updating `eax`, `esp` (stdcall cleanup), callee-saved registers, and guest
/// memory, without running the original body.
#[test]
fn hook_runs_on_direct_indirect_and_tail_calls() {
    let _serial = crate::tests_exec::serial();
    // Base 0x4000:
    //   fn 0 (0x4000): direct caller -> pushes arg 7, calls 0x4300, adds 100 to eax, ret
    //   fn 1 (0x4100): indirect caller -> pushes arg 9, calls [DATA+16], adds 200 to eax, ret
    //   fn 2 (0x4200): tail caller -> jmp 0x4300
    //   fn 3 (0x4300): hooked target -> writes sentinel 0xBAD0 to [DATA], mov eax, 0xDEAD, ret 4
    const BASE: u32 = CODE + 0x3000;
    const TARGET: u32 = BASE + 0x300;
    static HOOK_CALLS: AtomicU32 = AtomicU32::new(0);

    fn lifted_target(ctx: &mut Context) -> u32 {
        HOOK_CALLS.fetch_add(1, Ordering::Relaxed);
        let ret = ctx.pop32();
        let arg = ctx.pop32();
        ctx.memory.write::<u32>(DATA, arg.wrapping_mul(10));
        ctx.cpu.regs.eax = arg.wrapping_add(1000);
        ret
    }
    runtime::register_lifted(&[(TARGET, lifted_target)]);

    let direct_caller = b(|a| {
        a.push(7)?;
        a.call(TARGET as u64)?;
        a.add(eax, 100)?;
        a.ret()
    });
    let indirect_caller = b(|a| {
        a.push(9)?;
        a.mov(ecx, DATA + 16)?;
        a.call(dword_ptr(ecx))?;
        a.add(eax, 200)?;
        a.ret()
    });
    let tail_caller = b(|a| a.jmp(TARGET as u64));
    let target = b(|a| {
        a.mov(dword_ptr(DATA), 0xBAD0u32)?;
        a.mov(eax, 0xDEADu32)?;
        a.ret_1(4)
    });

    let Some(mut bnd) = build_bundle(
        "hook_calls",
        BASE,
        vec![direct_caller, indirect_caller, tail_caller, target],
        &[3],
    ) else {
        return;
    };

    // Unhooked callers must have zero mention of tcir_entry_hook.
    for i in 0..3 {
        assert!(!bnd.portable_ir[i].contains("tcir_entry_hook"));
        assert!(!bnd.native_ir[i].contains("tcir_entry_hook"));
        assert!(!bnd.wasm_ir[i].contains("tcir_entry_hook"));
    }
    assert!(bnd.portable_ir[3].contains("@tcir_entry_hook("));
    assert!(bnd.native_ir[3].contains("@tcir_entry_hook("));
    assert!(bnd.wasm_ir[3].contains("@tcir_entry_hook("));

    for (mode, loaded) in [("portable", &bnd.portable), ("native", &bnd.native)] {
        install_compiled_funcs(&mut bnd.ctx, &bnd.pcs, loaded);

        // 1. Direct call
        HOOK_CALLS.store(0, Ordering::Relaxed);
        reset_ctx(&mut bnd.ctx);
        bnd.ctx.cpu.regs.ebx = 0x1122_3344;
        let pc = runtime::tcir::enter(&mut bnd.ctx, bnd.pcs[0], bnd.pcs[0], loaded.fns[0]);
        assert_eq!(pc, DONE, "{mode} direct");
        assert_eq!(HOOK_CALLS.load(Ordering::Relaxed), 1, "{mode} direct");
        assert_eq!(bnd.ctx.cpu.regs.eax, 1107, "{mode} direct");
        assert_eq!(bnd.ctx.cpu.regs.ebx, 0x1122_3344, "{mode} direct");
        assert_eq!(bnd.ctx.cpu.regs.esp, STACK + 4, "{mode} direct");
        assert_eq!(bnd.ctx.memory.read::<u32>(DATA), 70, "{mode} direct");

        // 2. Indirect call (run twice to exercise both cold dispatch and warm func_cache)
        HOOK_CALLS.store(0, Ordering::Relaxed);
        for round in 0..2 {
            reset_ctx(&mut bnd.ctx);
            bnd.ctx.memory.write::<u32>(DATA + 16, TARGET);
            let pc = runtime::tcir::enter(&mut bnd.ctx, bnd.pcs[1], bnd.pcs[1], loaded.fns[1]);
            assert_eq!(pc, DONE, "{mode} indirect round {round}");
            assert_eq!(bnd.ctx.cpu.regs.eax, 1209, "{mode} indirect round {round}");
            assert_eq!(
                bnd.ctx.cpu.regs.esp,
                STACK + 4,
                "{mode} indirect round {round}"
            );
            assert_eq!(
                bnd.ctx.memory.read::<u32>(DATA),
                90,
                "{mode} indirect round {round}"
            );
        }
        assert_eq!(HOOK_CALLS.load(Ordering::Relaxed), 2, "{mode} indirect");

        // 3. Tail call (push stdcall arg 13 above return address DONE)
        HOOK_CALLS.store(0, Ordering::Relaxed);
        reset_ctx(&mut bnd.ctx);
        bnd.ctx.memory.write::<u32>(STACK + 4, 13);
        let pc = runtime::tcir::enter(&mut bnd.ctx, bnd.pcs[2], bnd.pcs[2], loaded.fns[2]);
        assert_eq!(pc, DONE, "{mode} tail");
        assert_eq!(HOOK_CALLS.load(Ordering::Relaxed), 1, "{mode} tail");
        assert_eq!(bnd.ctx.cpu.regs.eax, 1013, "{mode} tail");
        assert_eq!(bnd.ctx.cpu.regs.esp, STACK + 8, "{mode} tail");
        assert_eq!(bnd.ctx.memory.read::<u32>(DATA), 130, "{mode} tail");
    }
}

/// When `entry_hook` returns `None` (unregistered address), the hooked function runs its real
/// body unchanged, including across a mid-function call and mid-function resume. And when a
/// lifted hook calls `runtime::run_translated(ctx, target)`, the re-entry bypasses the hook
/// once and runs the real body (even across a mid-function call!), without re-triggering the
/// hook on mid-function resume.
#[test]
fn hook_none_and_run_translated_with_mid_function_call() {
    let _serial = crate::tests_exec::serial();
    // Base 0x5000:
    //   fn 0 (0x5000): caller -> mov eax, 5; call 0x5100; ret
    //   fn 1 (0x5100): hooked (NO registered lifted fn -> entry_hook returns None)
    //                  -> add eax, 10; call 0x5300; add eax, 100; ret
    //   fn 2 (0x5200): hooked (registered lifted fn calling run_translated!)
    //                  -> add eax, 20; call 0x5300; add eax, 200; ret
    //   fn 3 (0x5300): helper -> shl eax, 1; ret
    //   fn 4 (0x5400): caller of fn 2 -> mov eax, 5; call 0x5200; ret
    const BASE: u32 = CODE + 0x4000;
    const HOOK_NONE_PC: u32 = BASE + 0x100;
    const HOOK_WRAP_PC: u32 = BASE + 0x200;
    const HELPER_PC: u32 = BASE + 0x300;

    static WRAP_ENTRIES: AtomicU32 = AtomicU32::new(0);
    fn wrap_lifted(ctx: &mut Context) -> u32 {
        WRAP_ENTRIES.fetch_add(1, Ordering::Relaxed);
        let r = runtime::run_translated(ctx, HOOK_WRAP_PC);
        ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_add(1);
        r
    }
    runtime::register_lifted(&[(HOOK_WRAP_PC, wrap_lifted)]);

    let caller_none = b(|a| {
        a.mov(eax, 5)?;
        a.call(HOOK_NONE_PC as u64)?;
        a.ret()
    });
    let hooked_none = b(|a| {
        a.add(eax, 10)?;
        a.call(HELPER_PC as u64)?;
        a.add(eax, 100)?;
        a.ret()
    });
    let hooked_wrap = b(|a| {
        a.add(eax, 20)?;
        a.call(HELPER_PC as u64)?;
        a.add(eax, 200)?;
        a.ret()
    });
    let helper = b(|a| {
        a.shl(eax, 1)?;
        a.ret()
    });
    let caller_wrap = b(|a| {
        a.mov(eax, 5)?;
        a.call(HOOK_WRAP_PC as u64)?;
        a.ret()
    });

    let Some(mut bnd) = build_bundle(
        "hook_none_bypass",
        BASE,
        vec![caller_none, hooked_none, hooked_wrap, helper, caller_wrap],
        &[1, 2],
    ) else {
        return;
    };

    // Find the actual mid-function resume PC right after `call HELPER_PC` in `hooked_wrap`.
    let resume_pc = bnd.entries[2]
        .iter()
        .copied()
        .find(|&pc| pc != HOOK_WRAP_PC)
        .expect("hooked_wrap must have a mid-function resume entry");

    for (mode, loaded) in [("portable", &bnd.portable), ("native", &bnd.native)] {
        install_compiled_funcs(&mut bnd.ctx, &bnd.pcs, loaded);

        // 1. Hook returns None: ((5 + 10) * 2) + 100 = 130.
        reset_ctx(&mut bnd.ctx);
        let pc = runtime::tcir::enter(&mut bnd.ctx, bnd.pcs[0], bnd.pcs[0], loaded.fns[0]);
        assert_eq!(pc, DONE, "{mode} none");
        assert_eq!(bnd.ctx.cpu.regs.eax, 130, "{mode} none");
        assert_eq!(bnd.ctx.cpu.regs.esp, STACK + 4, "{mode} none");

        // 2. Hook wraps via run_translated: (((5 + 20) * 2) + 200) + 1 = 251, hook called ONCE.
        WRAP_ENTRIES.store(0, Ordering::Relaxed);
        reset_ctx(&mut bnd.ctx);
        let pc = runtime::tcir::enter(&mut bnd.ctx, bnd.pcs[4], bnd.pcs[4], loaded.fns[4]);
        assert_eq!(pc, DONE, "{mode} wrap");
        assert_eq!(WRAP_ENTRIES.load(Ordering::Relaxed), 1, "{mode} wrap count");
        assert_eq!(bnd.ctx.cpu.regs.eax, 251, "{mode} wrap");
        assert_eq!(bnd.ctx.cpu.regs.esp, STACK + 4, "{mode} wrap");

        // 3. Direct mid-function resume at `resume_pc` must NOT trigger the entry hook!
        WRAP_ENTRIES.store(0, Ordering::Relaxed);
        reset_ctx(&mut bnd.ctx);
        bnd.ctx.cpu.regs.eax = 50;
        let pc = runtime::tcir::enter(&mut bnd.ctx, resume_pc, HOOK_WRAP_PC, loaded.fns[2]);
        assert_eq!(pc, DONE, "{mode} mid-resume");
        assert_eq!(
            WRAP_ENTRIES.load(Ordering::Relaxed),
            0,
            "{mode} mid-resume must not call hook"
        );
        assert_eq!(bnd.ctx.cpu.regs.eax, 250, "{mode} mid-resume");
    }
}

/// A lifted hook that unwinds (`ctx.unwinding = true` + redirect target) or returns `Some(0)`
/// exits the caller cleanly without running the caller's post-call continuation.
#[test]
fn hook_unwind_and_return_zero() {
    let _serial = crate::tests_exec::serial();
    const BASE: u32 = CODE + 0x5000;
    const UNWIND_HOOK: u32 = BASE + 0x100;
    const ZERO_HOOK: u32 = BASE + 0x200;
    const REDIRECT_PC: u32 = 0x0007_7777;

    fn lifted_unwind(ctx: &mut Context) -> u32 {
        ctx.cpu.regs.eax = 0xBEEF;
        ctx.unwinding = true;
        REDIRECT_PC
    }
    fn lifted_zero(ctx: &mut Context) -> u32 {
        let _ = ctx.pop32();
        ctx.cpu.regs.eax = 0xCAFE;
        0
    }
    runtime::register_lifted(&[(UNWIND_HOOK, lifted_unwind), (ZERO_HOOK, lifted_zero)]);

    let caller_unwind = b(|a| {
        a.call(UNWIND_HOOK as u64)?;
        // Must NOT execute on unwind!
        a.mov(dword_ptr(DATA), 0xBAD1u32)?;
        a.ret()
    });
    let hooked_unwind = b(|a| {
        a.mov(eax, 1)?;
        a.ret()
    });
    let hooked_zero = b(|a| {
        a.mov(eax, 2)?;
        a.ret()
    });

    let Some(mut bnd) = build_bundle(
        "hook_unwind_zero",
        BASE,
        vec![caller_unwind, hooked_unwind, hooked_zero],
        &[1, 2],
    ) else {
        return;
    };

    for (mode, loaded) in [("portable", &bnd.portable), ("native", &bnd.native)] {
        install_compiled_funcs(&mut bnd.ctx, &bnd.pcs, loaded);

        // 1. Unwind skips caller's post-call store and returns REDIRECT_PC with unwinding=true.
        reset_ctx(&mut bnd.ctx);
        let pc = runtime::tcir::enter(&mut bnd.ctx, bnd.pcs[0], bnd.pcs[0], loaded.fns[0]);
        assert_eq!(pc, REDIRECT_PC, "{mode} unwind pc");
        assert!(bnd.ctx.unwinding, "{mode} unwinding flag");
        assert_eq!(bnd.ctx.cpu.regs.eax, 0xBEEF, "{mode} unwind eax");
        assert_eq!(
            bnd.ctx.memory.read::<u32>(DATA),
            0,
            "{mode} post-call store must not run"
        );

        // 2. Hook returning Some(0) is distinguished from None and returns 0 cleanly.
        reset_ctx(&mut bnd.ctx);
        bnd.ctx.memory.write::<u32>(STACK, 0);
        let pc = runtime::tcir::enter(&mut bnd.ctx, ZERO_HOOK, ZERO_HOOK, loaded.fns[2]);
        assert_eq!(pc, 0, "{mode} zero ret");
        assert_eq!(bnd.ctx.cpu.regs.eax, 0xCAFE, "{mode} zero eax");
    }
}
