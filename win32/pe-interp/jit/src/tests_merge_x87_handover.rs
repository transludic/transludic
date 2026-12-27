//! Point 3A merge audit tests: every new interpreter -> compiled hand-over introduced by
//! `ccc4195c7` (`@tcir_enter` / `enter_body`, direct Windows IAT calls `@tr_via_iat`, indirect
//! calls `@tr_via`, alloca-promoted frames, and `longjmp` unwinds) leaves x87 plain
//! (`FPU::to_plain()`) without adding cost to compiled code.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};

use iced_x86::code_asm::*;
use runtime::codemap::{EnterFn, IR_FLAGS_CLEAR};
use runtime::interp_api::{BlockExit, Flow, add_code_range, resume};
use runtime::{CPU, CodeMap, Cont, Context, FuncCacheSlot, Memory};

use crate::calls::{X86_64, X86_64_CHECKED};
use crate::facts::frame::{Around, Frame};
use crate::facts::{self, Options};
use crate::ir::Region;
use crate::llvm::{self, Addresses, BodyFacts};
use crate::tests_exec::Asm;
use crate::tests_facts::{Body, STRICT};
use crate::tests_tcexec_body::{at, link_predicted, link_regions};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, STACK, assemble, b, check_linked_call, install_leaf, load_modules, stubs,
};

fn run_interp(ctx: &mut Context, pc: u32) {
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    let r = resume(
        ctx,
        BlockExit {
            at: pc,
            next: pc,
            flow: Flow::Next,
            instrs: 0,
        },
    );
    assert_eq!(r, DONE, "interp resume({pc:#x}) returned {r:#x}");
}

fn install_bytes(ctx: &mut Context, pc: u32, body: Asm, name: &str) {
    let code = assemble(&body, pc, name);
    ctx.memory.bytes[pc as usize..][..code.len()].copy_from_slice(&code);
}

/// Shared `@tcir_enter` + `runtime::tcir::enter_body`: interpreted MMX (`pxor mm0, mm0`) and
/// `fld1; ffree st(0)` hand over plain x87 state into register-form `tr_X` bodies without any
/// manual `to_plain()` at the boundary.
#[test]
fn tcir_enter_body_x87_handover() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    add_code_range(CODE, CODE + 0x1000, true);

    let r0 = install_leaf(
        &mut ctx,
        at(0),
        b(|a| {
            a.emms()?;
            a.fld1()?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
    );
    let r1 = install_leaf(
        &mut ctx,
        at(1),
        b(|a| {
            a.fld(qword_ptr(esi))?;
            a.fadd_2(st0, st0)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
    );
    // Uncompiled interpreted helpers that leave non-plain internal x87 state until `interp::run`
    // exits through `to_plain()`.
    install_bytes(
        &mut ctx,
        at(2),
        b(|a| {
            a.pxor(mm0, mm0)?;
            a.ret()
        }),
        "interp_pxor",
    );
    install_bytes(
        &mut ctx,
        at(3),
        b(|a| {
            a.fld1()?;
            a.ffree(st0)?;
            a.ret()
        }),
        "interp_ffree",
    );

    let regions = [r0, r1];
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(&X86_64);
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let texts: Vec<String> = regions
        .iter()
        .map(|r| {
            llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                .1
                .expect("x86_64 register body")
        })
        .collect();
    let exports = format!(
        "{}{}{}\
         @tcx_enter = dso_local constant ptr @tcir_enter\n\
         @tcx_tr0 = dso_local constant ptr @tr_{:x}\n\
         @tcx_tr1 = dso_local constant ptr @tr_{:x}\n",
        llvm::tcir_enter_only(&X86_64),
        X86_64.declare(&format!("tr_{:x}", at(0))),
        X86_64.declare(&format!("tr_{:x}", at(1))),
        at(0),
        at(1),
    );
    let st = stubs(&BTreeSet::new());
    let mods: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        .chain([exports.as_str(), st.as_str()])
        .collect();
    let Some(m) = load_modules(&mods, "merge_tcir_enter_x87", &[at(0), at(1)]) else {
        return;
    };
    let enter_ptr = unsafe { *(m.dlsym_ptr("tcx_enter") as *const *const u8) };
    let enter_fn: EnterFn = unsafe { std::mem::transmute(enter_ptr) };
    let body0 = unsafe { *(m.dlsym_ptr("tcx_tr0") as *const *const u8) };
    let body1 = unsafe { *(m.dlsym_ptr("tcx_tr1") as *const *const u8) };

    // Case 1: interpreted `pxor mm0, mm0` -> `enter_body` -> compiled `emms; fld1; fstp`.
    ctx.cpu = CPU::default();
    ctx.cpu.regs.edi = DATA + 8;
    ctx.cpu.fpu.push(42.0);
    run_interp(&mut ctx, at(2));
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    let ret =
        unsafe { runtime::tcir::enter_body(&mut ctx, at(0), body0, IR_FLAGS_CLEAR, enter_fn) };
    assert_eq!(ret, DONE);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 1.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Case 2: interpreted `fld1; ffree st(0)` -> `enter_body` -> compiled `fld; fadd; fstp`.
    ctx.cpu = CPU::default();
    ctx.cpu.regs.esi = DATA;
    ctx.cpu.regs.edi = DATA + 8;
    ctx.memory.write::<f64>(DATA, 2.5);
    run_interp(&mut ctx, at(3));
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    let ret =
        unsafe { runtime::tcir::enter_body(&mut ctx, at(1), body1, IR_FLAGS_CLEAR, enter_fn) };
    assert_eq!(ret, DONE);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 5.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
}

/// Direct Windows IAT call (`@tr_via_iat` -> `@tcir_builtin`): a Windows API callback that runs
/// interpreted MMX or `ffree` code returns plain x87 state to the compiled caller.
#[test]
fn direct_winapi_iat_callback_x87_handover() {
    let _serial = crate::tests_exec::serial();
    const EXPECTED_THUNK: u32 = 0x7000_0088;
    static CALLBACK_PC: AtomicU32 = AtomicU32::new(0);

    fn mock_winapi_with_callback(ctx: &mut Context) -> Cont {
        let _ret = ctx.pop32();
        let cb = CALLBACK_PC.load(Ordering::SeqCst);
        let saved_esp = ctx.cpu.regs.esp;
        // Run guest callback through the real interpreter (`resume` -> `interp::run`).
        ctx.cpu.regs.esp = STACK - 0x100;
        ctx.memory.write::<u32>(STACK - 0x100, DONE);
        let r = resume(
            ctx,
            BlockExit {
                at: cb,
                next: cb,
                flow: Flow::Next,
                instrs: 0,
            },
        );
        assert_eq!(r, DONE);
        ctx.cpu.regs.esp = saved_esp;
        ctx.cpu.regs.eax = 0x1234;
        Cont(Context::return_from_x86, 0)
    }

    let caller_mmx = b(|a| {
        a.call(dword_ptr(DATA))?;
        a.emms()?;
        a.fld1()?;
        a.fld(qword_ptr(esi))?;
        a.faddp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let caller_ffree = b(|a| {
        a.call(dword_ptr(DATA))?;
        a.fld1()?;
        a.fld(qword_ptr(esi))?;
        a.faddp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    add_code_range(CODE, CODE + 0x1000, true);
    let r0 = install_leaf(&mut ctx, at(0), caller_mmx);
    let r1 = install_leaf(&mut ctx, at(1), caller_ffree);
    install_bytes(
        &mut ctx,
        at(2),
        b(|a| {
            a.pxor(mm0, mm0)?;
            a.ret()
        }),
        "cb_pxor",
    );
    install_bytes(
        &mut ctx,
        at(3),
        b(|a| {
            a.fld1()?;
            a.ffree(st0)?;
            a.ret()
        }),
        "cb_ffree",
    );

    let regions = [r0, r1];
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(&X86_64);
    for r in &regions {
        let call_at = r
            .blocks
            .iter()
            .find_map(|blk| match blk.ops.last() {
                Some(crate::ir::Op::Call(c)) => Some(c.exit.at),
                _ => None,
            })
            .expect("caller has IAT call");
        plan.iat_calls.insert(call_at, (EXPECTED_THUNK, 0));
    }
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let texts: Vec<String> = regions
        .iter()
        .map(|r| {
            llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                .1
                .expect("x86_64 body")
        })
        .collect();
    assert!(texts[0].contains("@tr_via_iat("), "{}", texts[0]);
    assert!(texts[1].contains("@tr_via_iat("), "{}", texts[1]);

    let iat_table = format!(
        "@tcx_iat_tbl = dso_local constant [1 x ptr] [ptr inttoptr (i64 {} to ptr)]\n",
        mock_winapi_with_callback as *const () as usize
    );
    let via_iat = llvm::tcir_via_iat_only(&X86_64, "tcx_iat_tbl", &iat_table);
    let extra = format!("{iat_table}{via_iat}");
    let st = stubs(&BTreeSet::new());
    let mods: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        .chain([extra.as_str(), st.as_str()])
        .collect();
    let Some(m) = load_modules(&mods, "merge_iat_x87", &[at(0), at(1)]) else {
        return;
    };

    for (idx, caller_pc, cb_pc) in [(0, at(0), at(2)), (1, at(1), at(3))] {
        CALLBACK_PC.store(cb_pc, Ordering::SeqCst);
        ctx.cpu = CPU::default();
        ctx.cpu.regs.esi = DATA + 0x10;
        ctx.cpu.regs.edi = DATA + 0x20;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(DATA, EXPECTED_THUNK);
        ctx.memory.write::<f64>(DATA + 0x10, 2.5);
        ctx.memory.write::<f64>(DATA + 0x20, 0.0);
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.depth = 1;
        ctx.unwinding = false;
        ctx.redirect = 0;
        m.reset_extern_calls("tcir_builtin");
        m.reset_extern_calls("tcir_call");
        let mem = ctx.memory.base_ptr();
        let st_ptr = (&raw mut ctx.cpu) as *mut u8;
        let r = unsafe { (m.fns[idx])(st_ptr, mem, caller_pc) };
        assert_eq!(r, DONE as u64);
        assert_eq!(m.extern_calls("tcir_builtin"), 1);
        assert_eq!(m.extern_calls("tcir_call"), 0);
        assert_eq!(ctx.cpu.regs.eax, 0x1234);
        assert_eq!(ctx.memory.read::<f64>(DATA + 0x20), 3.5);
        assert_eq!(ctx.cpu.fpu.st_top, 8);
    }
}

/// Indirect call (`@tr_via`): cold miss to an interpreted MMX/`ffree` callee leaves plain x87
/// for the compiled caller; warm `FuncCacheSlot::ir` hit stays in compiled code with 0 crossings.
#[test]
fn indirect_call_tr_via_x87_handover() {
    let _serial = crate::tests_exec::serial();
    // Per Intel SDM Vol. 1 Section 9.6, MMX must be followed by `emms` before x87 instructions;
    // `ffree st(0)` frees the slot directly so x87 can push immediately without `emms`.
    let caller_mmx = b(|a| {
        a.mov(ebx, dword_ptr(DATA))?;
        a.call(ebx)?;
        a.emms()?;
        a.fld1()?;
        a.fld(qword_ptr(esi))?;
        a.faddp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let caller_ffree = b(|a| {
        a.mov(ebx, dword_ptr(DATA))?;
        a.call(ebx)?;
        a.fld1()?;
        a.fld(qword_ptr(esi))?;
        a.faddp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let compiled_emms = b(|a| {
        a.emms()?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    let r0 = install_leaf(&mut ctx, at(0), caller_mmx);
    let r1 = install_leaf(&mut ctx, at(1), caller_ffree);
    let r2 = install_leaf(&mut ctx, at(2), compiled_emms);
    install_bytes(
        &mut ctx,
        at(3),
        b(|a| {
            a.pxor(mm0, mm0)?;
            a.ret()
        }),
        "via_pxor",
    );
    install_bytes(
        &mut ctx,
        at(4),
        b(|a| {
            a.fld1()?;
            a.ffree(st0)?;
            a.ret()
        }),
        "via_ffree",
    );

    let regions = [r0, r1, r2];
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(&X86_64);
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
    assert!(texts[1].contains("@tr_via("), "{}", texts[1]);

    let export = format!(
        "{}@tcx_tr2 = dso_local constant ptr @tr_{:x}\n",
        X86_64.declare(&format!("tr_{:x}", at(2))),
        at(2)
    );
    let st = stubs(&BTreeSet::new());
    let mods: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        .chain([export.as_str(), st.as_str()])
        .collect();
    let Some(m) = load_modules(&mods, "merge_tr_via_x87", &[at(0), at(1)]) else {
        return;
    };
    let body2 = unsafe { *(m.dlsym_ptr("tcx_tr2") as *const *const u8) };

    // Cold misses to interpreted `pxor mm0, mm0` (via caller_mmx) and `fld1; ffree st(0)` (via
    // caller_ffree): both must match the interpreter oracle (with canonical plain x87 at exit,
    // matching `interp::run`).
    ctx.clear_func_cache();
    for (entry_idx, entry_pc, target) in [(0, at(0), at(3)), (1, at(1), at(4))] {
        m.reset_extern_calls("tcir_call");
        let reset = |ctx: &mut Context| {
            crate::tests_tcexec_fns::init(ctx, 2);
            ctx.cpu.fpu = runtime::FPU::default();
            ctx.depth = 2;
            ctx.unwinding = false;
            ctx.cpu.regs.esi = DATA + 0x10;
            ctx.cpu.regs.edi = DATA + 0x20;
            ctx.memory.write::<u32>(DATA, target);
            ctx.memory.write::<f64>(DATA + 0x10, 2.5);
            ctx.memory.write::<f64>(DATA + 0x20, 0.0);
        };
        reset(&mut ctx);
        let ip =
            crate::tests_tcexec_fns::interp_until(&mut ctx, entry_pc, 100_000, Some(DONE)).unwrap();
        ctx.cpu.fpu.to_plain();
        let expected = crate::tests_tcexec_fns::out(&ctx, ip);
        reset(&mut ctx);
        let pc = runtime::tcir::enter(&mut ctx, entry_pc, entry_pc, m.fns[entry_idx]);
        assert_eq!(pc, DONE);
        let bad = crate::tests_tcexec_fns::diff(
            &crate::tests_tcexec_fns::out(&ctx, pc),
            &expected,
            crate::facts::ARITH,
        );
        assert!(bad.is_empty(), "tr_via cold {target:#x}: {bad:?}");
        assert_eq!(m.extern_calls("tcir_call"), 1);
        assert_eq!(ctx.memory.read::<f64>(DATA + 0x20), 3.5);
        assert_eq!(ctx.cpu.fpu.st_top, 8);
    }

    // Warm hit to compiled `tr_1400` (`emms`) stays in compiled code with 0 `tcir_call`.
    let slot =
        (at(2).wrapping_mul(0x9E37_79B1) >> (32 - runtime::FUNC_CACHE.trailing_zeros())) as usize;
    ctx.func_cache[slot] = FuncCacheSlot::ir(at(2), body2, at(2), IR_FLAGS_CLEAR);
    m.reset_extern_calls("tcir_call");
    assert!(!check_linked_call(&mut ctx, &m, at(0), DONE, |ctx| {
        ctx.cpu.regs.esi = DATA + 0x10;
        ctx.cpu.regs.edi = DATA + 0x20;
        ctx.memory.write::<u32>(DATA, at(2));
        ctx.memory.write::<f64>(DATA + 0x10, 2.5);
        ctx.memory.write::<f64>(DATA + 0x20, 0.0);
    }));
    assert_eq!(m.extern_calls("tcir_call"), 0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 0x20), 3.5);
}

/// Alloca-promoted frame calling a callee that runs in the interpreter (both via `tcc_1200`
/// direct stub -> `callee` -> `to_plain()` and via depth-bound refusal materializing promoted
/// slots into the interpreter): promoted locals and post-call compiled x87 match the interpreter.
#[test]
fn alloca_frame_x87_handover() {
    let _serial = crate::tests_exec::serial();

    let caller_mmx: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 8), eax)?;
        a.add(dword_ptr(ebp - 8), ecx)?;
        a.add(dword_ptr(ebp - 8), 5)?;
        a.call(at(1) as u64)?;
        a.mov(eax, dword_ptr(ebp - 8))?;
        a.add(eax, edx)?;
        a.emms()?;
        a.fld1()?;
        a.fld(qword_ptr(esi))?;
        a.faddp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        a.add(esp, 8)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let caller_ffree: Body = |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebx)?;
        a.sub(esp, 8)?;
        a.mov(dword_ptr(ebp - 8), eax)?;
        a.add(dword_ptr(ebp - 8), ecx)?;
        a.add(dword_ptr(ebp - 8), 5)?;
        a.call(at(1) as u64)?;
        a.mov(eax, dword_ptr(ebp - 8))?;
        a.add(eax, edx)?;
        a.fld1()?;
        a.fld(qword_ptr(esi))?;
        a.faddp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        a.add(esp, 8)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    };
    let interp_pxor: Body = |a| {
        a.pxor(mm0, mm0)?;
        a.ret()
    };
    let interp_ffree: Body = |a| {
        a.fld1()?;
        a.ffree(st0)?;
        a.ret()
    };

    for (tag, caller_body, callee_body) in [
        ("pxor", caller_mmx, interp_pxor),
        ("ffree", caller_ffree, interp_ffree),
    ] {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let r0 = install_leaf(&mut ctx, at(0), Box::new(caller_body));
        let r1 = install_leaf(&mut ctx, at(1), Box::new(callee_body));
        // Analyze both regions so `caller` proves `at(1)`'s cleanup & promotes `[ebp-8]` to
        // `%fslot_0 = alloca i32`, then link ONLY `r0` (with `tcc_1200` routing `at(1)` into
        // the interpreter stub `callee` -> `to_plain()`), exercising an interpreted hand-over
        // directly inside an alloca-promoted frame!
        let opt = Options {
            pops: true,
            ..STRICT
        };
        let facts = facts::analyze(&[&r0, &r1], opt, &|_| None);
        let frames: BTreeMap<u32, Frame> = facts.frames(
            opt,
            &Around {
                open: &|_| false,
                unseen: &|_| false,
                skip: &|_| false,
            },
        );
        let regions = [r0];
        let callees = BTreeSet::from([at(1)]);
        let Some(mut l) = link_regions(
            &format!("merge_alloca_x87_{tag}"),
            ctx,
            &regions,
            &callees,
            |pc| pc,
            |plan| {
                plan.frames = Some(frames);
                plan.addresses = Addresses::Flat;
            },
        ) else {
            return;
        };
        assert!(
            l.text[0].contains("%fslot_0 = alloca i32"),
            "{tag}: expected promoted local slot:\n{}",
            l.text[0]
        );
        // Normal path: promoted frame -> interpreted `tcc_1200` (`pxor` / `ffree`) -> plain x87.
        let reset = |ctx: &mut Context| {
            crate::tests_tcexec_fns::init(ctx, 2);
            ctx.cpu.fpu = runtime::FPU::default();
            ctx.depth = 2;
            ctx.unwinding = false;
            ctx.cpu.regs.eax = 0x100;
            ctx.cpu.regs.ecx = 0x23;
            ctx.cpu.regs.edx = 7;
            ctx.cpu.regs.esi = DATA + 0x10;
            ctx.cpu.regs.edi = DATA + 0x20;
            ctx.memory.write::<f64>(DATA + 0x10, 2.5);
            ctx.memory.write::<f64>(DATA + 0x20, 0.0);
        };
        reset(&mut l.ctx);
        let ip =
            crate::tests_tcexec_fns::interp_until(&mut l.ctx, at(0), 100_000, Some(DONE)).unwrap();
        l.ctx.cpu.fpu.to_plain();
        let expected = crate::tests_tcexec_fns::out(&l.ctx, ip);
        reset(&mut l.ctx);
        let pc = runtime::tcir::enter(&mut l.ctx, at(0), at(0), l.m.fns[0]);
        assert_eq!(pc, DONE);
        let bad = crate::tests_tcexec_fns::diff_frames(
            &crate::tests_tcexec_fns::out(&l.ctx, pc),
            &expected,
            crate::facts::ARITH,
        );
        assert!(bad.is_empty(), "{tag} normal path: {bad:?}");
        assert_eq!(l.ctx.cpu.regs.eax, 0x100 + 0x23 + 5 + 7);
        assert_eq!(l.ctx.memory.read::<f64>(DATA + 0x20), 3.5);
        assert_eq!(l.ctx.cpu.fpu.st_top, 8);

        // Depth-bound refusal inside a promoted frame calling compiled `@tr_1200` (`pxor`):
        // materializes `[ebp-8]` and hands off to the interpreter cleanly.
        if tag == "pxor" {
            let mut ctx2 = Context::new(
                CPU::default(),
                0,
                0,
                Memory::leak_new(1 << 20),
                CodeMap::EMPTY,
                CodeMap::EMPTY,
            );
            let rr0 = install_leaf(&mut ctx2, at(0), Box::new(caller_body));
            let rr1 = install_leaf(&mut ctx2, at(1), Box::new(callee_body));
            let regs2 = [rr0, rr1];
            let facts2 = facts::analyze(&[&regs2[0], &regs2[1]], opt, &|_| None);
            let frames2 = facts2.frames(
                opt,
                &Around {
                    open: &|_| false,
                    unseen: &|_| false,
                    skip: &|_| false,
                },
            );
            let Some(mut l2) = link_regions(
                "merge_alloca_x87_depth",
                ctx2,
                &regs2,
                &BTreeSet::new(),
                |pc| pc,
                |plan| {
                    plan.registers = Some(&X86_64_CHECKED); // counts calls, as wasm does
                    plan.frames = Some(frames2);
                    plan.addresses = Addresses::Flat;
                },
            ) else {
                return;
            };
            assert!(
                l2.text[0].contains("%fslot_0 = alloca i32"),
                "{}",
                l2.text[0]
            );
            unsafe { *l2.m.limit = 2 };
            let left =
                crate::tests_tcexec_fns::check_linked_rest(&mut l2.ctx, &l2.m, at(0), |ctx| {
                    ctx.cpu.fpu = runtime::FPU::default();
                    ctx.cpu.regs.eax = 0x100;
                    ctx.cpu.regs.ecx = 0x23;
                    ctx.cpu.regs.edx = 7;
                    ctx.cpu.regs.esi = DATA + 0x10;
                    ctx.cpu.regs.edi = DATA + 0x20;
                    ctx.memory.write::<f64>(DATA + 0x10, 2.5);
                    ctx.memory.write::<f64>(DATA + 0x20, 0.0);
                });
            assert_eq!(left, at(1), "{tag}: expected depth-bound refusal at callee");
        }
    }
}

/// `longjmp` from an interpreted helper that leaves non-plain x87 (`pxor mm0, mm0` or
/// `fld1; ffree st(0)`) back into a compiled caller's resume point: compiled x87 operations
/// after the `setjmp` return see plain x87 state and match the interpreter exactly.
#[test]
fn longjmp_from_interp_x87_handover() {
    let _serial = crate::tests_exec::serial();
    const BUF: u32 = DATA + 0x40;

    let restore_pxor = b(|a| {
        a.pxor(mm0, mm0)?;
        a.mov(ebp, dword_ptr(edx))?;
        a.mov(esp, dword_ptr(edx + 4))?;
        a.add(esp, 4)?;
        a.jmp(dword_ptr(edx + 8))
    });
    let restore_ffree = b(|a| {
        a.fld1()?;
        a.ffree(st0)?;
        a.mov(ebp, dword_ptr(edx))?;
        a.mov(esp, dword_ptr(edx + 4))?;
        a.add(esp, 4)?;
        a.jmp(dword_ptr(edx + 8))
    });

    for (tag, needs_emms, restore) in [
        ("pxor", true, restore_pxor),
        ("ffree", false, restore_ffree),
    ] {
        let c = b(move |a| {
            let mut resumed = a.create_label();
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.mov(edx, BUF)?;
            a.call(at(1) as u64)?;
            a.test(eax, eax)?;
            a.jnz(resumed)?;
            a.mov(edx, BUF)?;
            a.mov(eax, 1)?;
            a.call(at(2) as u64)?;
            a.set_label(&mut resumed)?;
            if needs_emms {
                a.emms()?;
            }
            a.fld1()?;
            a.fld(qword_ptr(esi))?;
            a.faddp(st1, st0)?;
            a.fstp(qword_ptr(edi))?;
            a.pop(ebp)?;
            a.ret()
        });
        let s = b(|a| {
            a.mov(dword_ptr(edx), ebp)?;
            a.mov(dword_ptr(edx + 4), esp)?;
            a.mov(ecx, dword_ptr(esp))?;
            a.mov(dword_ptr(edx + 8), ecx)?;
            a.xor(eax, eax)?;
            a.ret()
        });
        let Some(mut l) = link_predicted(
            &format!("merge_longjmp_x87_{tag}"),
            vec![c, s],
            vec![restore],
            &HashMap::new(),
            BodyFacts::default(),
            None,
            &[],
        ) else {
            return;
        };
        let reset = |ctx: &mut Context| {
            crate::tests_tcexec_fns::init(ctx, 2);
            ctx.cpu.fpu = runtime::FPU::default();
            (ctx.depth, ctx.unwinding) = (2, false);
            ctx.cpu.regs.esi = DATA + 0x10;
            ctx.cpu.regs.edi = DATA + 0x20;
            ctx.memory.write::<f64>(DATA + 0x10, 2.5);
            ctx.memory.write::<f64>(DATA + 0x20, 0.0);
        };
        reset(&mut l.ctx);
        crate::tests_tcexec_fns::interp_until(&mut l.ctx, CODE, 10_000, Some(DONE)).unwrap();
        l.ctx.cpu.fpu.to_plain();
        let expected = crate::tests_tcexec_fns::out(&l.ctx, DONE);
        reset(&mut l.ctx);
        let (mut pc, mut entries) = (CODE, 0);
        while pc != DONE {
            assert!(entries < 10 && (CODE..at(1)).contains(&pc), "{pc:#x}");
            l.ctx.unwinding = false;
            pc = runtime::tcir::enter(&mut l.ctx, pc, CODE, l.m.fns[0]);
            assert_eq!(l.ctx.depth, 2);
            entries += 1;
        }
        let bad = crate::tests_tcexec_fns::diff(
            &crate::tests_tcexec_fns::out(&l.ctx, DONE),
            &expected,
            crate::facts::ARITH,
        );
        assert!(bad.is_empty(), "{tag}: {bad:?}");
        assert!(entries >= 2, "{tag}: expected longjmp re-entry");
        assert_eq!(l.ctx.memory.read::<f64>(DATA + 0x20), 3.5);
        assert_eq!(l.ctx.cpu.fpu.st_top, 8);
    }
}

/// Real production indirect call path (`@tr_via` -> `runtime::tcir::tcir_call` ->
/// `Context::dispatch` -> `runtime::interp::run`) WITHOUT the test `callee()` stub: confirms
/// `runtime::interp::run` itself calls `to_plain()` on return into `@tr_via`.
#[test]
fn indirect_call_tr_via_real_tcir_call_x87_handover() {
    let _serial = crate::tests_exec::serial();
    let caller_mmx = b(|a| {
        a.mov(ebx, dword_ptr(DATA))?;
        a.call(ebx)?;
        a.emms()?;
        a.fld1()?;
        a.fld(qword_ptr(esi))?;
        a.faddp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let caller_ffree = b(|a| {
        a.mov(ebx, dword_ptr(DATA))?;
        a.call(ebx)?;
        a.fld1()?;
        a.fld(qword_ptr(esi))?;
        a.faddp(st1, st0)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    add_code_range(CODE, CODE + 0x1000, true);
    let r0 = install_leaf(&mut ctx, at(0), caller_mmx);
    let r1 = install_leaf(&mut ctx, at(1), caller_ffree);
    install_bytes(
        &mut ctx,
        at(2),
        b(|a| {
            a.pxor(mm0, mm0)?;
            a.ret()
        }),
        "real_via_pxor",
    );
    install_bytes(
        &mut ctx,
        at(3),
        b(|a| {
            a.fld1()?;
            a.ffree(st0)?;
            a.ret()
        }),
        "real_via_ffree",
    );

    let regions = [r0, r1];
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(&X86_64);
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
    assert!(texts[1].contains("@tr_via("), "{}", texts[1]);

    let st = stubs(&BTreeSet::new());
    let mods: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        .chain([st.as_str()])
        .collect();
    let Some(m) = load_modules(&mods, "merge_tr_via_real_tcir_call", &[at(0), at(1)]) else {
        return;
    };
    // Point `tcir_call` directly at the production `runtime::tcir::tcir_call`, bypassing the test
    // `call_out`/`callee` stub completely so `Context::dispatch` -> `runtime::interp::run` runs.
    let tcir_call_slot = m.dlsym_ptr("tcx_p_tcir_call") as *mut usize;
    unsafe { *tcir_call_slot = runtime::tcir::tcir_call as *const () as usize };

    for (idx, entry_pc, target) in [(0, at(0), at(2)), (1, at(1), at(3))] {
        ctx.clear_func_cache();
        ctx.cpu = CPU::default();
        ctx.depth = 1;
        ctx.unwinding = false;
        ctx.redirect = 0;
        ctx.cpu.regs.esi = DATA + 0x10;
        ctx.cpu.regs.edi = DATA + 0x20;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(DATA, target);
        ctx.memory.write::<f64>(DATA + 0x10, 2.5);
        ctx.memory.write::<f64>(DATA + 0x20, 0.0);
        ctx.memory.write::<u32>(STACK, DONE);
        m.reset_extern_calls("tcir_call");
        let pc = runtime::tcir::enter(&mut ctx, entry_pc, entry_pc, m.fns[idx]);
        assert_eq!(pc, DONE, "real tcir_call target={target:#x}");
        assert_eq!(m.extern_calls("tcir_call"), 1);
        assert_eq!(ctx.memory.read::<f64>(DATA + 0x20), 3.5);
        assert_eq!(ctx.cpu.fpu.st_top, 8);
    }
}

/// `longjmp` from an interpreted helper back into a compiled caller with `BodyFacts.owners`
/// populated: the outer activation resumes locally via its owner check in 1 entry (without
/// returning to the trampoline) and compiled x87 after the resume sees plain x87 state.
#[test]
fn longjmp_from_interp_owner_resume_x87_handover() {
    let _serial = crate::tests_exec::serial();
    const BUF: u32 = DATA + 0x40;

    let restore_pxor = b(|a| {
        a.pxor(mm0, mm0)?;
        a.mov(ebp, dword_ptr(edx))?;
        a.mov(esp, dword_ptr(edx + 4))?;
        a.add(esp, 4)?;
        a.jmp(dword_ptr(edx + 8))
    });
    let restore_ffree = b(|a| {
        a.fld1()?;
        a.ffree(st0)?;
        a.mov(ebp, dword_ptr(edx))?;
        a.mov(esp, dword_ptr(edx + 4))?;
        a.add(esp, 4)?;
        a.jmp(dword_ptr(edx + 8))
    });

    for (tag, needs_emms, restore) in [
        ("pxor", true, restore_pxor),
        ("ffree", false, restore_ffree),
    ] {
        // Outer function calls setjmp (at(1)), then calls inner compiled helper (at(2)) which
        // calls interpreted `restore` (at(3)). With `BodyFacts.owners` on `next_pc` (`(true, -4)`),
        // `at(0)` recognizes its own EBP frame on `EXIT_JUMP` and resumes locally in 1 entry.
        let make_outer = move || {
            b(move |a| {
                let mut resumed = a.create_label();
                a.push(ebp)?;
                a.mov(ebp, esp)?;
                a.mov(edx, BUF)?;
                a.call(at(1) as u64)?;
                a.test(eax, eax)?;
                a.jnz(resumed)?;
                a.call(at(2) as u64)?;
                a.set_label(&mut resumed)?;
                if needs_emms {
                    a.emms()?;
                }
                a.fld1()?;
                a.fld(qword_ptr(esi))?;
                a.faddp(st1, st0)?;
                a.fstp(qword_ptr(edi))?;
                a.pop(ebp)?;
                a.ret()
            })
        };
        let bytes = assemble(&make_outer(), CODE, "owner_resume_outer");
        let next_pc = iced_x86::Decoder::with_ip(32, &bytes, CODE as u64, 0)
            .into_iter()
            .find(|i| i.flow_control() == iced_x86::FlowControl::Call)
            .expect("setjmp call")
            .next_ip32();
        let setjmp = b(|a| {
            a.mov(dword_ptr(edx), ebp)?;
            a.mov(dword_ptr(edx + 4), esp)?;
            a.mov(ecx, dword_ptr(esp))?;
            a.mov(dword_ptr(edx + 8), ecx)?;
            a.xor(eax, eax)?;
            a.ret()
        });
        let inner = b(|a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.mov(edx, BUF)?;
            a.mov(eax, 1)?;
            a.call(at(3) as u64)?;
            a.pop(ebp)?;
            a.ret()
        });
        let mut facts = BodyFacts::default();
        facts.owners.insert(CODE, [(next_pc, (true, -4))].into());
        let Some(mut l) = link_predicted(
            &format!("merge_longjmp_owner_x87_{tag}"),
            vec![make_outer(), setjmp, inner],
            vec![restore],
            &HashMap::new(),
            facts,
            None,
            &[],
        ) else {
            return;
        };
        let reset = |ctx: &mut Context| {
            crate::tests_tcexec_fns::init(ctx, 2);
            ctx.cpu.fpu = runtime::FPU::default();
            (ctx.depth, ctx.unwinding) = (2, false);
            ctx.cpu.regs.esi = DATA + 0x10;
            ctx.cpu.regs.edi = DATA + 0x20;
            ctx.memory.write::<f64>(DATA + 0x10, 2.5);
            ctx.memory.write::<f64>(DATA + 0x20, 0.0);
        };
        reset(&mut l.ctx);
        crate::tests_tcexec_fns::interp_until(&mut l.ctx, CODE, 10_000, Some(DONE)).unwrap();
        l.ctx.cpu.fpu.to_plain();
        let expected = crate::tests_tcexec_fns::out(&l.ctx, DONE);
        reset(&mut l.ctx);
        let (mut pc, mut entries) = (CODE, 0);
        while pc != DONE {
            assert!(entries < 10 && (CODE..at(1)).contains(&pc), "{pc:#x}");
            l.ctx.unwinding = false;
            pc = runtime::tcir::enter(&mut l.ctx, pc, CODE, l.m.fns[0]);
            assert_eq!(l.ctx.depth, 2);
            entries += 1;
        }
        let bad = crate::tests_tcexec_fns::diff(
            &crate::tests_tcexec_fns::out(&l.ctx, DONE),
            &expected,
            crate::facts::ARITH,
        );
        assert!(bad.is_empty(), "{tag}: {bad:?}");
        assert_eq!(
            entries, 1,
            "{tag}: BodyFacts.owners should resume locally in 1 entry without trampoline re-entry"
        );
        assert_eq!(l.ctx.memory.read::<f64>(DATA + 0x20), 3.5);
        assert_eq!(l.ctx.cpu.fpu.st_top, 8);
    }
}
