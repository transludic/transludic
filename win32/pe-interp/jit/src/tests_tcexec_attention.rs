//! Native per-thread attention polling & in-place service (`PERF-GAP.design-03-attention.md` and
//! `PERF-GAP.design2-03-code-size.md` §6 cases 1–5 & 11):
//! - Native register-form bodies drop `@tcir_max_depth`, `DEPTH_OFF`, and per-call refused exits;
//!   Wasm32 and `X86_64_CHECKED` keep them.
//! - Case 1: Main loop calling a small function + timer served in place (0 interpreted steps).
//! - Case 2: Timer while `ESP = 0x47` (data-as-ESP, Deus Ex renderer): deferred without stack push.
//! - Case 3: Timer with live flags, `DF=1`, non-empty x87 stack, and live XMM registers: all survive.
//! - Case 4: Callback that redirects (`longjmp`) or thread termination (`ATTN_TERMINATE`) unwinds.
//! - Case 5: Call-free spin loop polls attention and responds to timers and `SuspendThread`.
//! - Case 11: Deep recursion and mutual/tail recursion cut cycles without per-call depth counters.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use iced_x86::code_asm::*;
use runtime::exit_kind::{ATTN_OFF, DEPTH_OFF, EXIT_TERMINATE, unpack};
use runtime::interrupt::{
    ATTN_SUSPEND, ATTN_TERMINATE, ATTN_TIMER, register_attention, serve_attention_with,
    signal_thread,
};
use runtime::{CPU, Context, Flags, Memory};

use crate::calls::{WASM32, X86_64, X86_64_CHECKED};
use crate::ir::Region;
use crate::llvm::{self, BodyFacts, compute_cycle_cuts};
use crate::tests_exec::Asm;
use crate::tests_tcexec_body::{Linked, at, link_regions};
use crate::tests_tcexec_fns::{CODE, DATA, DONE, STACK, b, extern_index, init, install_leaf};

thread_local! {
    static TEST_TIMER: RefCell<Option<Box<dyn FnMut(&mut Context)>>> = const { RefCell::new(None) };
    static TEST_SUSPEND: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
}

fn dispatch_timer(ctx: &mut Context) {
    TEST_TIMER.with(|cell| {
        if let Some(f) = cell.borrow_mut().as_mut() {
            f(ctx);
        }
    });
}

fn dispatch_suspend() {
    TEST_SUSPEND.with(|cell| {
        if let Some(f) = cell.borrow_mut().as_mut() {
            f();
        }
    });
}

unsafe extern "C-unwind" fn test_tcir_attention(st: *mut u8, pc: u32) -> u64 {
    let ctx = unsafe { &mut *(st.sub(std::mem::offset_of!(Context, cpu)) as *mut Context) };
    serve_attention_with(
        ctx,
        pc,
        Some(dispatch_timer),
        None,
        Some(dispatch_suspend),
        None,
    )
}

fn install_attention_hook(l: &Linked) {
    let idx = extern_index("tcir_attention");
    let slot = l.m.ptrs[idx];
    unsafe {
        *slot = test_tcir_attention as *const () as usize;
    }
}

fn attention_calls(l: &Linked) -> u32 {
    let idx = extern_index("tcir_attention");
    unsafe { *l.m.calls[idx] }
}

fn link_native(name: &str, funs: Vec<Asm>, facts: BodyFacts) -> Option<Linked> {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions: Vec<Region> = (0..)
        .zip(funs)
        .map(|(k, f)| install_leaf(&mut ctx, at(k), f))
        .collect();
    link_regions(
        name,
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.bodies = facts;
        },
    )
}

fn run_body_raw(l: &mut Linked, entry: u32) -> u64 {
    let mem = l.ctx.memory.base_ptr();
    let st =
        unsafe { (&mut l.ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    unsafe { l.m.fns[0](st, mem, entry) }
}

/// Native x86-64 register-form bodies have zero `@tcir_max_depth` or `DEPTH_OFF` references;
/// polls appear only at loop headers and call-graph cycle cuts; Wasm32 and `X86_64_CHECKED`
/// keep depth checks intact.
#[test]
fn native_bodies_drop_depth_counter_and_refused_exits() {
    let _serial = crate::tests_exec::serial();
    let acyclic_caller = b(|a| {
        a.call(at(1) as u64)?;
        a.add(eax, 1)?;
        a.ret()
    });
    let small_leaf = b(|a| {
        a.add(eax, ecx)?;
        a.ret()
    });
    let looping_caller = b(|a| {
        let mut lp = a.create_label();
        a.set_label(&mut lp)?;
        a.call(at(1) as u64)?;
        a.dec(edx)?;
        a.jnz(lp)?;
        a.ret()
    });
    let recursive = b(|a| {
        let mut done = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.dec(ecx)?;
        a.call(at(3) as u64)?;
        a.inc(eax)?;
        a.set_label(&mut done)?;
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
    let regions: Vec<Region> = [acyclic_caller, small_leaf, looping_caller, recursive]
        .into_iter()
        .enumerate()
        .map(|(k, f)| install_leaf(&mut ctx, at(k as u32), f))
        .collect();
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let resolve = |pc: u32| Some(format!("tcc_{pc:x}"));
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(&X86_64);
    let cuts = compute_cycle_cuts(&regions, None);
    assert!(cuts.contains(&at(3)), "recursive function must be cut");
    assert!(!cuts.contains(&at(0)) && !cuts.contains(&at(1)) && !cuts.contains(&at(2)));
    plan.bodies.poll_entries = Some(cuts);

    let depth_gep = format!(", i64 {DEPTH_OFF}\n");
    let attn_gep = format!(", i64 {ATTN_OFF}\n");
    for (k, r) in regions.iter().enumerate() {
        let native = llvm::module_tc_body(r, &by_pc, &resolve, &plan, &X86_64);
        assert!(
            !native.contains("@tcir_max_depth"),
            "fn {k} kept max_depth:\n{native}"
        );
        assert!(
            !native.contains(&depth_gep),
            "fn {k} kept DEPTH_OFF:\n{native}"
        );
        assert!(
            native.contains("\"probe-stack\"=\"inline-asm\""),
            "fn {k} missing probe-stack:\n{native}"
        );
        let expect_poll = k == 2 || k == 3;
        assert_eq!(
            native.contains("@tcir_attention("),
            expect_poll,
            "fn {k} attention poll mismatch:\n{native}"
        );
        assert_eq!(
            native.contains(&attn_gep),
            expect_poll,
            "fn {k} ATTN_OFF mismatch:\n{native}"
        );
    }
    // Wasm32 and X86_64_CHECKED keep depth checks and do not emit native attention polls.
    for row in [&WASM32, &X86_64_CHECKED] {
        let checked = llvm::module_tc_body(&regions[0], &by_pc, &resolve, &plan, row);
        assert!(
            checked.contains("@tcir_max_depth"),
            "{}: missing max_depth",
            row.arch
        );
        assert!(
            checked.contains(&depth_gep),
            "{}: missing DEPTH_OFF",
            row.arch
        );
        assert!(
            !checked.contains("@tcir_attention("),
            "{}: unexpected attention",
            row.arch
        );
    }
}

/// Case 1: Main loop calling a small function + timer interrupt served in place: 0 interpreted
/// instructions, 1 compiled entry, exact result and all ticks observed.
#[test]
fn case1_main_loop_and_timer_served_in_place_zero_interp() {
    let _serial = crate::tests_exec::serial();
    const TICKS_ADDR: u32 = DATA + 0x40;
    let main_loop = b(|a| {
        let mut lp = a.create_label();
        a.mov(ecx, 50_000)?;
        a.xor(eax, eax)?;
        a.set_label(&mut lp)?;
        a.call(at(1) as u64)?;
        a.dec(ecx)?;
        a.jnz(lp)?;
        a.ret()
    });
    let small = b(|a| {
        a.add(eax, 3)?;
        a.ret()
    });
    let Some(mut l) = link_native("attn_case1", vec![main_loop, small], Default::default()) else {
        return;
    };
    install_attention_hook(&l);
    init(&mut l.ctx, 0);
    l.ctx.memory.write::<u32>(TICKS_ADDR, 0);
    l.ctx.cpu.regs.esp = STACK;
    l.ctx.memory.write::<u32>(STACK, DONE);

    let fired = std::sync::Arc::new(AtomicU32::new(0));
    let fired_cb = fired.clone();
    TEST_TIMER.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move |ctx| {
            let n = ctx.memory.read::<u32>(TICKS_ADDR) + 1;
            ctx.memory.write::<u32>(TICKS_ADDR, n);
            // Clobber scratch registers inside the callback; serve_attention must restore them!
            ctx.cpu.regs.eax = 0xdead_beef;
            ctx.cpu.regs.ecx = 1;
            fired_cb.fetch_add(1, Ordering::Relaxed);
        }));
    });
    let tid = 0x7001;
    let _reg = unsafe { register_attention(tid, &l.ctx.attention) };
    // Deliver an immediate tick plus concurrent ticks from a background thread.
    signal_thread(tid, ATTN_TIMER);
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let stop_bg = stop.clone();
    let bg = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::Acquire) {
            signal_thread(tid, ATTN_TIMER);
            std::thread::yield_now();
        }
    });
    let res = run_body_raw(&mut l, CODE);
    stop.store(true, Ordering::Release);
    bg.join().unwrap();
    TEST_TIMER.with(|cell| *cell.borrow_mut() = None);

    assert_eq!(
        unpack(res),
        (0, DONE),
        "must return directly in 1 entry (0 interp steps)"
    );
    assert_eq!(l.ctx.cpu.regs.eax, 50_000 * 3);
    assert_eq!(l.ctx.cpu.regs.ecx, 0);
    assert!(fired.load(Ordering::Relaxed) >= 1);
    assert_eq!(
        l.ctx.memory.read::<u32>(TICKS_ADDR),
        fired.load(Ordering::Relaxed)
    );
    assert!(attention_calls(&l) >= 1);
}

/// Case 2: Timer interrupt while `ESP = 0x47` (Deus Ex renderer using ESP as a data register).
/// The timer sees `ESP = 0x47`, defers without touching guest memory at `[0x47]`, and the loop
/// completes with `ESP` and all data intact.
#[test]
fn case2_timer_while_esp_is_data_0x47() {
    let _serial = crate::tests_exec::serial();
    const SAVE_ESP: u32 = DATA + 0x50;
    let renderer = b(|a| {
        let mut lp = a.create_label();
        a.mov(dword_ptr(SAVE_ESP), esp)?;
        a.mov(esp, 0x47)?;
        a.mov(ecx, 1000)?;
        a.xor(eax, eax)?;
        a.set_label(&mut lp)?;
        // Read-only invariant-address load triggers an attention poll without touching [esp].
        a.mov(edx, dword_ptr(DATA + 0x54))?;
        a.add(eax, esp)?;
        a.add(eax, edx)?;
        a.dec(ecx)?;
        a.jnz(lp)?;
        a.mov(esp, dword_ptr(SAVE_ESP))?;
        a.ret()
    });
    let Some(mut l) = link_native("attn_case2_esp47", vec![renderer], Default::default()) else {
        return;
    };
    install_attention_hook(&l);
    init(&mut l.ctx, 0);
    l.ctx.memory.write::<u32>(DATA + 0x54, 5);
    l.ctx.cpu.regs.esp = STACK;
    l.ctx.memory.write::<u32>(STACK, DONE);

    let saw_0x47 = std::sync::Arc::new(AtomicU32::new(0));
    let saw_cb = saw_0x47.clone();
    TEST_TIMER.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move |ctx| {
            if ctx.cpu.regs.esp == 0x47 {
                saw_cb.fetch_add(1, Ordering::Relaxed);
                // Defer just like winmm::time::on_interrupt when esp_on_stack is false!
                return;
            }
            panic!("unexpected esp {:#x}", ctx.cpu.regs.esp);
        }));
    });
    l.ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
    let res = run_body_raw(&mut l, CODE);
    TEST_TIMER.with(|cell| *cell.borrow_mut() = None);

    assert_eq!(unpack(res), (0, DONE));
    assert_eq!(saw_0x47.load(Ordering::Relaxed), 1);
    assert_eq!(l.ctx.cpu.regs.eax, 1000 * (0x47 + 5));
    assert_eq!(l.ctx.cpu.regs.esp, STACK + 4);
}

/// Case 3: Timer served in place with live arithmetic flags (CF=1), `DF=1`, non-empty x87 stack
/// (`st(0)` and `st(1)`), and live XMM registers (`xmm0`, `xmm1`) while the callback clobbers all
/// of them. Every piece of state must survive intact.
#[test]
fn case3_timer_preserves_live_flags_df_x87_xmm() {
    let _serial = crate::tests_exec::serial();
    const SRC: u32 = DATA + 0x100;
    const DST: u32 = DATA + 0x200;
    const X87_IN: u32 = DATA + 0x300;
    const X87_OUT: u32 = DATA + 0x310;
    const XMM_IN: u32 = DATA + 0x320;
    const XMM_OUT: u32 = DATA + 0x340;
    let body = b(|a| {
        let mut lp = a.create_label();
        a.fld(qword_ptr(X87_IN))?; // st(0) = 1.5
        a.fld(qword_ptr(X87_IN + 8))?; // st(0) = 2.25, st(1) = 1.5
        a.movups(xmm1, xmmword_ptr(XMM_IN))?;
        a.movups(xmm0, xmmword_ptr(XMM_IN + 16))?;
        a.mov(esi, SRC + 12)?;
        a.mov(edi, DST + 12)?;
        a.mov(ebx, 4)?;
        a.xor(eax, eax)?;
        a.std()?; // DF = 1!
        a.stc()?; // CF = 1!
        a.set_label(&mut lp)?;
        // Call inside loop guarantees attention poll at `lp` while CF, DF=1, x87, xmm0/1 are live!
        a.adc(eax, 10)?; // consumes CF=1 on first trip (adds 11), CF=0 thereafter (adds 10)
        a.movsd()?; // copies [esi] -> [edi] backwards because DF=1!
        a.fadd_2(st0, st1)?; // st(0) += 1.5
        a.addps(xmm0, xmm1)?;
        a.call(at(1) as u64)?; // leaf that preserves DF, x87, xmm
        a.clc()?; // CF = 0 for remaining trips
        a.sub(ebx, 1)?;
        a.jnz(lp)?;
        a.cld()?;
        a.fstp(qword_ptr(X87_OUT))?;
        a.fstp(qword_ptr(X87_OUT + 8))?;
        a.movups(xmmword_ptr(XMM_OUT), xmm0)?;
        a.ret()
    });
    let leaf = b(|a| {
        a.nop()?;
        a.ret()
    });
    let Some(mut l) = link_native("attn_case3_state", vec![body, leaf], Default::default()) else {
        return;
    };
    install_attention_hook(&l);
    init(&mut l.ctx, 0);
    for k in 0..4u32 {
        l.ctx.memory.write::<u32>(SRC + 4 * k, 0x100 + k);
        l.ctx.memory.write::<u32>(DST + 4 * k, 0);
    }
    l.ctx.memory.write::<u64>(X87_IN, 1.5f64.to_bits());
    l.ctx.memory.write::<u64>(X87_IN + 8, 2.25f64.to_bits());
    let v1: [f32; 4] = [1.0, 2.0, 3.0, 4.0];
    let v0: [f32; 4] = [10.0, 20.0, 30.0, 40.0];
    for k in 0..4 {
        l.ctx
            .memory
            .write::<u32>(XMM_IN + 4 * k as u32, v1[k].to_bits());
        l.ctx
            .memory
            .write::<u32>(XMM_IN + 16 + 4 * k as u32, v0[k].to_bits());
    }
    l.ctx.cpu.regs.esp = STACK;
    l.ctx.memory.write::<u32>(STACK, DONE);

    let fired = std::sync::Arc::new(AtomicU32::new(0));
    let fired_cb = fired.clone();
    TEST_TIMER.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move |ctx| {
            // Confirm live DF=1 and CF=1 reached the attention boundary.
            assert!(
                ctx.cpu.flags.contains(Flags::DF),
                "DF=1 must be visible before callback"
            );
            assert!(
                ctx.cpu.flags.contains(Flags::CF),
                "CF=1 must be visible before callback"
            );
            // Aggressively clobber every register, flag, x87 slot, and XMM register.
            ctx.cpu.flags = Flags::empty();
            ctx.cpu.regs.eax = 0xbaad_f00d;
            ctx.cpu.regs.ebx = 0xbaad_f00d;
            ctx.cpu.regs.esi = 0;
            ctx.cpu.regs.edi = 0;
            ctx.cpu.fpu.st = [-999.0; 8];
            ctx.cpu.fpu.st_top = 8;
            ctx.cpu64.xmm = [0xffff_ffff_ffff_ffff_ffff_ffff_ffff_ffff; 16];
            fired_cb.fetch_add(1, Ordering::Relaxed);
        }));
    });
    l.ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
    let res = run_body_raw(&mut l, CODE);
    TEST_TIMER.with(|cell| *cell.borrow_mut() = None);

    assert_eq!(unpack(res), (0, DONE));
    assert_eq!(fired.load(Ordering::Relaxed), 1);
    // Trip 1: 0 + 10 + CF(1) = 11; trips 2..4: +10 each => 41.
    assert_eq!(l.ctx.cpu.regs.eax, 41);
    for k in 0..4u32 {
        assert_eq!(
            l.ctx.memory.read::<u32>(DST + 4 * k),
            0x100 + k,
            "DF=1 copy lane {k}"
        );
    }
    assert_eq!(
        f64::from_bits(l.ctx.memory.read::<u64>(X87_OUT)),
        2.25 + 4.0 * 1.5
    );
    assert_eq!(f64::from_bits(l.ctx.memory.read::<u64>(X87_OUT + 8)), 1.5);
    for k in 0..4 {
        let got = f32::from_bits(l.ctx.memory.read::<u32>(XMM_OUT + 4 * k as u32));
        assert_eq!(got, v0[k] + 4.0 * v1[k], "xmm0 lane {k}");
    }
}

/// Case 4: A callback that redirects (`longjmp`) unwinds cleanly to the target (or resumes
/// locally when owner facts match); `ATTN_TERMINATE` unwinds all compiled frames cleanly all
/// the way out even on deep recursion.
#[test]
fn case4_callback_longjmp_and_terminate_unwind() {
    let _serial = crate::tests_exec::serial();
    // Subcase A: redirect out of a polled loop inside a nested callee.
    let outer = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.call(at(1) as u64)?;
        a.pop(ebp)?;
        a.ret()
    });
    let inner_loop = b(|a| {
        let mut lp = a.create_label();
        a.set_label(&mut lp)?;
        a.call(at(2) as u64)?;
        a.jmp(lp)
    });
    let leaf = b(|a| a.ret());
    let Some(mut l) = link_native(
        "attn_case4_lj",
        vec![outer, inner_loop, leaf],
        Default::default(),
    ) else {
        return;
    };
    install_attention_hook(&l);
    init(&mut l.ctx, 0);
    l.ctx.cpu.regs.esp = STACK;
    l.ctx.memory.write::<u32>(STACK, DONE);
    const TARGET: u32 = DATA + 0x777;
    TEST_TIMER.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move |ctx| {
            ctx.cpu.regs.eax = 0x99;
            ctx.cpu.regs.esp = STACK + 4;
            ctx.redirect = TARGET;
        }));
    });
    l.ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
    let pc = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
    TEST_TIMER.with(|cell| *cell.borrow_mut() = None);
    assert_eq!(pc, TARGET);
    assert!(l.ctx.unwinding);
    assert_eq!(l.ctx.cpu.regs.eax, 0x99);

    // Subcase B: ATTN_TERMINATE in recursive function unwinds ALL compiled frames out with
    // EXIT_TERMINATE and sets ctx.terminating = true.
    let rec = b(|a| {
        let mut base = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(base)?;
        a.dec(ecx)?;
        a.call(at(0) as u64)?;
        a.inc(eax)?;
        a.ret()?;
        a.set_label(&mut base)?;
        a.ret()
    });
    let Some(mut l) = link_native("attn_case4_term", vec![rec], Default::default()) else {
        return;
    };
    install_attention_hook(&l);
    init(&mut l.ctx, 0);
    l.ctx.cpu.regs.ecx = 5;
    l.ctx.cpu.regs.esp = STACK;
    l.ctx.memory.write::<u32>(STACK, DONE);
    l.ctx.attention.fetch_or(ATTN_TERMINATE, Ordering::Release);
    let raw = run_body_raw(&mut l, CODE);
    assert_eq!(unpack(raw), (EXIT_TERMINATE, CODE));

    // Through `runtime::tcir::enter`, EXIT_TERMINATE sets both unwinding and terminating.
    l.ctx.unwinding = false;
    l.ctx.terminating = false;
    l.ctx.cpu.regs.esp = STACK;
    l.ctx.attention.fetch_or(ATTN_TERMINATE, Ordering::Release);
    let pc = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
    assert_eq!(pc, CODE);
    assert!(l.ctx.unwinding);
    assert!(l.ctx.terminating);
}

/// Case 5: Call-free spin loop `while (*(u32*)FLAG == 0) {}` still polls attention and responds
/// to both timers (setting `FLAG = 1`) and `SuspendThread` (`ATTN_SUSPEND` safepoint hook).
#[test]
fn case5_call_free_spin_loop_polls_timer_and_suspend() {
    let _serial = crate::tests_exec::serial();
    const FLAG: u32 = DATA + 0x80;
    let spin = b(|a| {
        let mut lp = a.create_label();
        a.set_label(&mut lp)?;
        a.mov(eax, dword_ptr(FLAG))?;
        a.test(eax, eax)?;
        a.jz(lp)?;
        a.ret()
    });
    let Some(mut l) = link_native("attn_case5_spin", vec![spin], Default::default()) else {
        return;
    };
    assert!(
        l.text[0].contains("@tcir_attention("),
        "call-free spin loop must contain attention poll:\n{}",
        l.text[0]
    );
    install_attention_hook(&l);
    init(&mut l.ctx, 0);
    l.ctx.memory.write::<u32>(FLAG, 0);
    l.ctx.cpu.regs.esp = STACK;
    l.ctx.memory.write::<u32>(STACK, DONE);

    let suspended = std::sync::Arc::new(AtomicU32::new(0));
    let susp_cb = suspended.clone();
    TEST_SUSPEND.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move || {
            susp_cb.fetch_add(1, Ordering::Relaxed);
        }));
    });
    TEST_TIMER.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move |ctx| {
            ctx.memory.write::<u32>(FLAG, 0x1234);
        }));
    });
    let tid = 0x7005;
    let _reg = unsafe { register_attention(tid, &l.ctx.attention) };
    let bg = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(2));
        signal_thread(tid, ATTN_SUSPEND);
        std::thread::sleep(std::time::Duration::from_millis(2));
        signal_thread(tid, ATTN_TIMER);
    });
    let res = run_body_raw(&mut l, CODE);
    bg.join().unwrap();
    TEST_TIMER.with(|cell| *cell.borrow_mut() = None);
    TEST_SUSPEND.with(|cell| *cell.borrow_mut() = None);

    assert_eq!(unpack(res), (0, DONE));
    assert_eq!(l.ctx.cpu.regs.eax, 0x1234);
    assert!(suspended.load(Ordering::Relaxed) >= 1);
}

/// Case 11: Deep native recursion and mutual recursion run natively without per-call depth
/// counters, while cutting every cycle in the call/tail graph.
#[test]
fn case11_deep_recursion_and_mutual_cycle_cuts() {
    let _serial = crate::tests_exec::serial();
    // Mutual recursion: even(n) -> odd(n-1) -> even(n-2), 2,000 levels deep!
    let even = b(|a| {
        let mut done = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.dec(ecx)?;
        a.call(at(1) as u64)?;
        a.add(eax, 1)?;
        a.ret()?;
        a.set_label(&mut done)?;
        a.xor(eax, eax)?;
        a.ret()
    });
    let odd = b(|a| {
        let mut done = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.dec(ecx)?;
        a.call(at(0) as u64)?;
        a.add(eax, 2)?;
        a.ret()?;
        a.set_label(&mut done)?;
        a.mov(eax, 10)?;
        a.ret()
    });
    let Some(mut l) = link_native("attn_case11_mutual", vec![even, odd], Default::default()) else {
        return;
    };
    // Exactly one function of the 2-cycle is cut (at(0)), and neither references max_depth.
    assert!(l.text[0].contains("@tcir_attention(") || l.text[1].contains("@tcir_attention("));
    assert!(!l.text[0].contains("@tcir_max_depth") && !l.text[1].contains("@tcir_max_depth"));
    install_attention_hook(&l);
    init(&mut l.ctx, 0);
    l.ctx.cpu.regs.ecx = 2000;
    l.ctx.cpu.regs.esp = STACK;
    l.ctx.memory.write::<u32>(STACK, DONE);
    l.ctx.depth = 0;

    let res = run_body_raw(&mut l, CODE);
    assert_eq!(unpack(res), (0, DONE));
    // 1000 even frames (+1 each) + 1000 odd frames (+2 each) = 3000.
    assert_eq!(l.ctx.cpu.regs.eax, 3000);
    assert_eq!(l.ctx.depth, 0, "native calls do not touch Context::depth");
}

/// H51 / H387: on native unchecked rows, tail jumps (`tail_body`) and cross-form jumps do NOT
/// check `ATTN_OFF` or unwind on pending attention (`compute_cycle_cuts` already covers every
/// cycle with an in-place poll), while cross-form non-tail jumps bound nesting directly against
/// `HOST_STACK_FLOOR_OFF` (`Context::host_stack_floor`, independent of `Context::depth`) via
/// `@llvm.stacksave.p0()` without forcing a host frame pointer.
#[test]
fn h51_native_tail_jumps_ignore_attention_and_cross_form_jumps_bound_host_stack() {
    use crate::tests_tcexec_fns::{assemble, blocks_of};
    use runtime::exit_kind::{EXIT_UNWIND, HOST_STACK_FLOOR_OFF};

    let _serial = crate::tests_exec::serial();
    // 1. Plain tail jump (`tail_body`): A tail-jumps to B. Pending attention must NOT cause an
    //    EXIT_UNWIND; A jumps straight to B and returns normally, leaving attention pending for
    //    the enclosing loop / cycle-cut poll to serve in place.
    let tail_a = b(|a| {
        a.add(eax, 1)?;
        a.jmp(at(1) as u64)
    });
    let tail_b = b(|a| {
        a.add(eax, 2)?;
        a.ret()
    });
    let Some(mut lt) = link_native("h51_native_tail", vec![tail_a, tail_b], Default::default())
    else {
        return;
    };
    assert!(
        !lt.text[0].contains(&format!("i64 {ATTN_OFF}")),
        "tail_body must not poll ATTN_OFF on native rows:\n{}",
        lt.text[0]
    );
    init(&mut lt.ctx, 0);
    lt.ctx.cpu.regs.eax = 10;
    lt.ctx.cpu.regs.esp = STACK;
    lt.ctx.memory.write::<u32>(STACK, DONE);
    lt.ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
    let raw = run_body_raw(&mut lt, CODE);
    assert_eq!(
        unpack(raw),
        (0, DONE),
        "pending attention on native tail_body must not unwind"
    );
    assert_eq!(lt.ctx.cpu.regs.eax, 13);
    assert_eq!(
        lt.ctx.attention.load(Ordering::Acquire),
        ATTN_TIMER,
        "attention stays pending for the enclosing poll"
    );

    // 2. Acyclic cross-form jumps: A (primary) -> B's middle body (`tm_B`) -> C (primary,
    //    `call_tail_as_ret`). Pending attention must NOT unwind; elevated `ctx.depth` must NOT
    //    trigger the cross-form jump nesting bound either.
    let b_mid = at(1) + 1; // after 1-byte `nop`
    let acyclic_a = b(move |a| {
        a.add(eax, 1)?;
        a.jmp(b_mid as u64)
    });
    let acyclic_b = b(|a| {
        a.nop()?;
        a.add(eax, 2)?;
        a.jmp(at(2) as u64)
    });
    let acyclic_c = b(|a| {
        a.add(eax, 4)?;
        a.ret()
    });
    let mut actx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let ra = install_leaf(&mut actx, at(0), acyclic_a);
    let bytes_ab = assemble(&acyclic_b, at(1), "h51_acyclic_b");
    actx.memory.bytes[at(1) as usize..at(1) as usize + bytes_ab.len()].copy_from_slice(&bytes_ab);
    let blocks_ab = blocks_of(&bytes_ab, at(1), &[b_mid]);
    let refs_ab: Vec<_> = blocks_ab.iter().map(|(p, v)| (*p, &v[..])).collect();
    let rb = crate::front::tcfn::lower(&crate::front::tcfn::form(at(1), &refs_ab).unwrap()).0;
    let rc = install_leaf(&mut actx, at(2), acyclic_c);
    let ac_regions = vec![ra, rb, rc];
    let ac_by_pc: HashMap<u32, &Region> = ac_regions.iter().map(|r| (r.pc, r)).collect();
    let mut ac_plan = llvm::Indirect::new(&ac_regions, &[], |_| true);
    let host_row = crate::calls::Row::of(std::env::consts::ARCH).unwrap_or(&crate::calls::X86_64);
    ac_plan.registers = Some(host_row);
    let ac_resolve = |pc: u32| Some(format!("tcc_{:x}", if pc == b_mid { at(1) } else { pc }));
    let ac_text: Vec<String> = ac_regions
        .iter()
        .map(|r| {
            let (_, native) = llvm::module_tc_linked(r, &ac_by_pc, &ac_resolve, &ac_plan);
            native.expect("native row")
        })
        .collect();
    assert!(
        ac_text[0].contains(&format!("@tm_{:x}(", at(1))),
        "A should call B's middle body:\n{}",
        ac_text[0]
    );
    assert!(
        ac_text[1].contains(&format!("@tr_{:x}(", at(2))),
        "B's middle body should call C's primary body:\n{}",
        ac_text[1]
    );
    assert!(
        !ac_text[0].contains(&format!("i64 {ATTN_OFF}"))
            && !ac_text[0].contains(&format!("i64 {DEPTH_OFF}"))
            && ac_text[0].contains(&format!("i64 {HOST_STACK_FLOOR_OFF}"))
            && ac_text[0].contains("@llvm.stacksave.p0()"),
        "native begin_bounded_call must compare @llvm.stacksave.p0() against HOST_STACK_FLOOR_OFF:\n{}",
        ac_text[0]
    );
    // H387 / H448: verify `@llvm.stacksave.p0()` does not force a frame pointer on x86-64 or ARM64
    // (`asm()` joins instruction tokens with single spaces).
    if let Some(code) = crate::tests_calls::asm(&X86_64, &ac_text[0]) {
        assert!(
            !code.iter().any(|l| l.contains("movq %rsp, %rbp")),
            "H387/H448: @llvm.stacksave.p0() must not force a frame pointer on x86-64:\n{}",
            code.join("\n")
        );
    }
    let mut ac_plan_arm = llvm::Indirect::new(&ac_regions, &[], |_| true);
    ac_plan_arm.registers = Some(&crate::calls::ARM64);
    let (_, arm_ll) = llvm::module_tc_linked(&ac_regions[0], &ac_by_pc, &ac_resolve, &ac_plan_arm);
    if let Some(code) = crate::tests_calls::asm(&crate::calls::ARM64, &arm_ll.expect("arm64 row")) {
        assert!(
            !code
                .iter()
                .any(|l| l.contains("mov x29, sp") || l.contains("add x29, sp")),
            "H387/H448: @llvm.stacksave.p0() must not force a frame pointer on ARM64:\n{}",
            code.join("\n")
        );
    }
    let ac_stubs = crate::tests_tcexec_fns::stubs(&BTreeSet::new());
    let mut ac_modules: Vec<&str> = ac_text.iter().map(String::as_str).collect();
    ac_modules.push(&ac_stubs);
    let Some(ac_m) = crate::tests_tcexec_fns::load_modules(
        &ac_modules,
        "h51_native_acyclic_cross",
        &[CODE, at(1)],
    ) else {
        return;
    };

    // Subtest 2a: middle-entry jump completes even with pending attention and high ctx.depth.
    init(&mut actx, 0);
    actx.cpu.regs.eax = 10;
    actx.cpu.regs.esp = STACK;
    actx.memory.write::<u32>(STACK, DONE);
    actx.depth = 100;
    actx.host_stack_floor = runtime::host_sp().saturating_sub(256 * 1024) as u64;
    actx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
    let mem = actx.memory.base_ptr();
    let st =
        unsafe { (&mut actx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    let raw = unsafe { ac_m.fns[0](st, mem, CODE) };
    assert_eq!(unpack(raw), (0, DONE));
    assert_eq!(actx.cpu.regs.eax, 17);
    assert_eq!(
        actx.depth, 100,
        "begin_bounded_call must not touch ctx.depth"
    );

    // Subtest 2b: call_tail_as_ret (`tm_B` -> `tr_C`) completes even with pending attention.
    init(&mut actx, 0);
    actx.cpu.regs.eax = 20;
    actx.cpu.regs.esp = STACK;
    actx.memory.write::<u32>(STACK, DONE);
    actx.depth = 100;
    actx.host_stack_floor = runtime::host_sp().saturating_sub(256 * 1024) as u64;
    actx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
    let mem = actx.memory.base_ptr();
    let st =
        unsafe { (&mut actx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    let raw = unsafe { ac_m.fns[1](st, mem, b_mid) };
    assert_eq!(unpack(raw), (0, DONE));
    assert_eq!(actx.cpu.regs.eax, 26);
    assert_eq!(actx.depth, 100);

    // 3. Cross-form jump loop: A (primary) jumps into middle of B (`tm_B`), and `tm_B` jumps
    //    back to A (`call_tail_as_ret`). 5000 iterations must unwind periodically via
    //    `ctx.host_stack_floor` (ignoring `ctx.depth = 100`) instead of overflowing the host stack.
    let cross_a = b(move |a| {
        let mut done = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.dec(ecx)?;
        a.add(eax, 1)?;
        a.jmp(b_mid as u64)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let cross_b = b(|a| {
        a.nop()?;
        a.add(eax, 2)?;
        a.jmp(at(0) as u64)
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let r_a = install_leaf(&mut ctx, at(0), cross_a);
    let bytes_b = assemble(&cross_b, at(1), "h51_cross_b");
    ctx.memory.bytes[at(1) as usize..at(1) as usize + bytes_b.len()].copy_from_slice(&bytes_b);
    let blocks_b = blocks_of(&bytes_b, at(1), &[b_mid]);
    let refs_b: Vec<_> = blocks_b.iter().map(|(p, v)| (*p, &v[..])).collect();
    let formed_b = crate::front::tcfn::form(at(1), &refs_b).unwrap();
    let r_b = crate::front::tcfn::lower(&formed_b).0;
    assert!(
        r_b.entries.iter().any(|&(pc, _)| pc == b_mid),
        "B must have middle entry at {b_mid:#x}"
    );
    let regions = vec![r_a, r_b];
    let c_by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut c_plan = llvm::Indirect::new(&regions, &[], |_| true);
    c_plan.registers = Some(host_row);
    let c_resolve = |pc: u32| Some(format!("tcc_{:x}", if pc == b_mid { at(1) } else { pc }));
    let c_text: Vec<String> = regions
        .iter()
        .map(|r| {
            let (_, native) = llvm::module_tc_linked(r, &c_by_pc, &c_resolve, &c_plan);
            native.expect("native row")
        })
        .collect();
    assert!(
        c_text[0].contains(&format!("@tm_{:x}(", at(1))),
        "A should call B's middle body:\n{}",
        c_text[0]
    );
    assert!(
        c_text[1].contains(&format!("@tr_{:x}(", at(0))),
        "B's middle body should call A's primary body:\n{}",
        c_text[1]
    );
    let c_stubs = crate::tests_tcexec_fns::stubs(&BTreeSet::new());
    let mut c_modules: Vec<&str> = c_text.iter().map(String::as_str).collect();
    c_modules.push(&c_stubs);
    let Some(c_m) =
        crate::tests_tcexec_fns::load_modules(&c_modules, "h51_native_cross", &[CODE, at(1)])
    else {
        return;
    };

    init(&mut ctx, 0);
    ctx.cpu.regs.ecx = 5000;
    ctx.cpu.regs.eax = 0;
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    ctx.depth = 100;
    ctx.host_stack_floor = runtime::host_sp().saturating_sub(32 * 1024) as u64;
    ctx.attention.store(0, Ordering::Relaxed);
    let mut pc = CODE;
    let mut unwinds = 0u32;
    loop {
        let idx = if pc == CODE { 0 } else { 1 };
        let mem = ctx.memory.base_ptr();
        let st = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        };
        let res = unsafe { c_m.fns[idx](st, mem, pc) };
        let (kind, next) = unpack(res);
        assert_eq!(ctx.depth, 100, "ctx.depth must stay untouched");
        if kind == 0 && next == DONE {
            break;
        }
        assert_eq!(kind, EXIT_UNWIND, "unexpected exit ({kind}, {next:#x})");
        unwinds += 1;
        assert!(unwinds < 200, "too many unwinds");
        pc = next;
    }
    assert!(
        unwinds >= 2,
        "expected periodic unwinds at host_stack_floor bound, got {unwinds}"
    );
    assert_eq!(ctx.cpu.regs.eax, 5000 * 3);
    assert_eq!(ctx.cpu.regs.ecx, 0);
}

/// H51: a timer tick (`ATTN_TIMER`) arriving right before a tail jump inside an outer loop must
/// be served in place by the outer loop's poll rather than unwinding the tail jump and dropping
/// the outer loop into the interpreter (`dropped_entries()` stays 0).
#[test]
fn h51_timer_tick_on_tail_jump_in_outer_loop_drops_zero_entries() {
    let _serial = crate::tests_exec::serial();
    // Outer loop: calls thunk `at(1)` (which tail-jumps to `at(2)`) `ecx` times.
    // On native builds, the return address inside `outer` is not in the dispatch table.
    let outer = b(|a| {
        let mut lp = a.create_label();
        let mut done = a.create_label();
        a.set_label(&mut lp)?;
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.call(at(1) as u64)?;
        a.dec(ecx)?;
        a.jmp(lp)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let mut a = CodeAssembler::new(32).unwrap();
    outer(&mut a).unwrap();
    let outer_bytes = a.assemble(CODE as u64).unwrap();
    let outer_ret_pc = iced_x86::Decoder::with_ip(32, &outer_bytes, CODE as u64, 0)
        .iter()
        .find(|ins| ins.mnemonic() == iced_x86::Mnemonic::Call)
        .expect("outer call instruction")
        .next_ip() as u32;
    // Incremental-link style thunk: tail-jumps to `leaf` (`at(2)`).
    let thunk = b(|a| {
        a.add(eax, 1)?;
        a.jmp(at(2) as u64)
    });
    let leaf = b(|a| {
        a.add(eax, 2)?;
        a.ret()
    });
    let Some(mut l) = link_native(
        "h51_outer_tail_loop",
        vec![outer, thunk, leaf],
        Default::default(),
    ) else {
        return;
    };
    assert!(
        l.text[0].contains("@tcir_attention("),
        "outer loop must have an in-place attention poll:\n{}",
        l.text[0]
    );
    assert!(
        !l.text[1].contains(&format!("i64 {ATTN_OFF}")),
        "tail-jump thunk must not check ATTN_OFF:\n{}",
        l.text[1]
    );
    install_attention_hook(&l);

    // Raise `ATTN_TIMER` repeatedly so it is pending across tail jumps during the outer loop.
    let ticks = std::sync::Arc::new(AtomicU32::new(0));
    let ticks_cb = ticks.clone();
    TEST_TIMER.with(|cell| {
        *cell.borrow_mut() = Some(Box::new(move |ctx: &mut Context| {
            let n = ticks_cb.fetch_add(1, Ordering::Relaxed) + 1;
            if n < 5 {
                // Re-arm timer so the next tail jump sees pending ATTN_TIMER before the loop poll.
                ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
            }
        }));
    });

    let dropped_before = runtime::interp_api::dropped_entries();
    init(&mut l.ctx, 0);
    // Register the native dispatch table: function entries plus `dropped` for the return address
    // inside `outer` (matching native `tc` builds where return addresses are not entries).
    static FNS_PTR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    FNS_PTR.store(l.m.fns[0] as usize, Ordering::Relaxed);
    fn f_outer(ctx: &mut Context, entry: u32) -> u32 {
        // Arm ATTN_TIMER after `enter_func` so compiled `outer` and its tail-jump thunk see it.
        ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
        let f: runtime::tcir::TFn = unsafe { std::mem::transmute(FNS_PTR.load(Ordering::Relaxed)) };
        runtime::tcir::enter(ctx, entry, CODE, f)
    }
    l.ctx.blocks = runtime::CodeMap::made(&[(
        runtime::RETURN_FROM_X86_ADDR32,
        Context::return_from_x86 as runtime::ContFn,
    )]);
    l.ctx.funcs = runtime::CodeMap::made(&[
        (CODE, f_outer as runtime::FuncFn),
        (
            outer_ret_pc,
            runtime::interp_api::dropped as runtime::FuncFn,
        ),
        (at(1), runtime::interp_api::dropped as runtime::FuncFn),
        (at(2), runtime::interp_api::dropped as runtime::FuncFn),
    ]);
    l.ctx.cpu.regs.eax = 0;
    l.ctx.cpu.regs.ecx = 50;
    l.ctx.cpu.regs.esp = STACK;
    l.ctx
        .call32_x86(runtime::Cont(Context::enter_func, CODE), Vec::new());
    TEST_TIMER.with(|cell| *cell.borrow_mut() = None);

    assert_eq!(l.ctx.cpu.regs.eax, 50 * 3);
    assert_eq!(l.ctx.cpu.regs.ecx, 0);
    assert_eq!(ticks.load(Ordering::Relaxed), 5);
    assert!(attention_calls(&l) >= 5);
    assert_eq!(
        runtime::interp_api::dropped_entries() - dropped_before,
        0,
        "timer tick on tail jump in outer loop must drop zero entries"
    );
}

/// H10: A loop whose only call is a verified IAT import (`call [iat_slot]` -> `@tr_via_iat` ->
/// `@tcir_builtin`, which already polls `ctx.attention`) does not emit a redundant attention poll.
#[test]
fn iat_call_loop_elides_redundant_attention_poll() {
    let iat_loop = b(|a| {
        let mut lp = a.create_label();
        a.set_label(&mut lp)?;
        a.call(dword_ptr(DATA))?;
        a.dec(ecx)?;
        a.jnz(lp)?;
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
    let r = install_leaf(&mut ctx, at(0), iat_loop);
    let call_at = r
        .blocks
        .iter()
        .find_map(|b| match b.ops.last() {
            Some(crate::ir::Op::Call(c)) => Some(c.exit.at),
            _ => None,
        })
        .expect("loop contains indirect call");
    let by_pc = HashMap::from([(r.pc, &r)]);
    let resolve = |pc: u32| Some(format!("tcc_{pc:x}"));
    for row in [&X86_64, &crate::calls::ARM64] {
        let mut plan_plain = llvm::Indirect::new(std::slice::from_ref(&r), &[], |_| true);
        plan_plain.registers = Some(row);
        let ll_plain = llvm::module_tc_body(&r, &by_pc, &resolve, &plan_plain, row);
        assert!(
            ll_plain.contains("@tcir_attention("),
            "{}: unverified indirect call loop must poll attention\n{ll_plain}",
            row.arch
        );

        let mut plan_iat = llvm::Indirect::new(std::slice::from_ref(&r), &[], |_| true);
        plan_iat.registers = Some(row);
        plan_iat.iat_calls.insert(call_at, (0x7000_0048, 0));
        let ll_iat = llvm::module_tc_body(&r, &by_pc, &resolve, &plan_iat, row);
        assert!(
            ll_iat.contains("@tr_via_iat("),
            "{}: expected verified IAT call\n{ll_iat}",
            row.arch
        );
        assert!(
            !ll_iat.contains("@tcir_attention("),
            "{}: verified IAT call loop must not emit redundant attention poll\n{ll_iat}",
            row.arch
        );
    }
}

/// H348: generated register-form code with 200 levels of recursion where each level makes a
/// compiled direct call (`@tr_<thunk>`) to a thunk that tail-jumps via `jmp [eax+8]`
/// (`@tcir_jump`) back to the recursive function must complete without capping at 64 or
/// executing a single interpreter step.
#[test]
fn h348_register_form_direct_call_and_indirect_tail_jump_recursion() {
    use std::sync::atomic::AtomicUsize;

    let _serial = crate::tests_exec::serial();
    // fn 0 (rec, at(0)): if edx == 0 return; dec edx; inc ebx; call at(1); ret
    let rec = b(|a| {
        let mut done = a.create_label();
        a.test(edx, edx)?;
        a.jz(done)?;
        a.dec(edx)?;
        a.inc(ebx)?;
        a.call(at(1) as u64)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    // fn 1 (thunk, at(1)): mov eax, [ecx]; jmp dword ptr [eax+8]
    let thunk = b(|a| {
        a.mov(eax, dword_ptr(ecx))?;
        a.jmp(dword_ptr(eax + 8))
    });
    let Some(mut lt) = link_native("h348_reg_rec_thunk", vec![rec, thunk], Default::default())
    else {
        return;
    };
    assert!(
        lt.text[0].contains(&format!("@tr_{:x}(", at(1))) && !lt.text[0].contains("@tcir_call("),
        "rec must emit a compiled direct register-form call to thunk:\n{}",
        lt.text[0]
    );
    assert!(
        lt.text[1].contains("@tcir_jump("),
        "thunk must emit @tcir_jump for jmp [eax+8]:\n{}",
        lt.text[1]
    );

    static ENTRY_PTR: AtomicUsize = AtomicUsize::new(0);
    ENTRY_PTR.store(lt.m.fns[0] as *const () as usize, Ordering::Release);
    fn dispatch_rec(ctx: &mut Context, entry: u32) -> u32 {
        let f: runtime::tcir::TFn =
            unsafe { std::mem::transmute(ENTRY_PTR.load(Ordering::Acquire)) };
        runtime::tcir::enter(ctx, entry, CODE, f)
    }
    static FUNCS: &[(u32, runtime::FuncFn)] = &[(CODE, dispatch_rec)];
    lt.ctx.funcs = runtime::CodeMap::made(FUNCS);

    // Object at DATA points to vtable at DATA + 16; vtable[2] (+8) holds rec (CODE).
    init(&mut lt.ctx, 0);
    lt.ctx.memory.write::<u32>(DATA, DATA + 16);
    lt.ctx.memory.write::<u32>(DATA + 16 + 8, CODE);
    lt.ctx.cpu.regs.ecx = DATA;
    lt.ctx.cpu.regs.edx = 200;
    lt.ctx.cpu.regs.ebx = 0;
    lt.ctx.cpu.regs.esp = STACK;
    lt.ctx.memory.write::<u32>(STACK, DONE);

    // Let `tcir_jump` arm the real `compute_host_stack_floor()` budget (~950 KiB on a 2 MiB test
    // thread, up to 4 MiB on an 8 MiB main thread); 200 debug frames (~300 KiB) fit with 0 unwinds.
    lt.ctx.host_stack_floor = 0;
    let dropped_before = runtime::interp_api::dropped_entries();
    let raw = run_body_raw(&mut lt, CODE);
    let dropped_after = runtime::interp_api::dropped_entries();
    assert_ne!(
        lt.ctx.host_stack_floor, 0,
        "H387: tcir_jump must arm host_stack_floor lazily when entered standalone"
    );

    let jump_calls = unsafe { *lt.m.calls[extern_index("tcir_jump")] };
    assert_eq!(
        unpack(raw),
        (0, DONE),
        "H348/H387: 200-level register-form direct-call + tcir_jump recursion must return cleanly"
    );
    assert_eq!(lt.ctx.cpu.regs.edx, 0);
    assert_eq!(lt.ctx.cpu.regs.ebx, 200);
    assert_eq!(
        jump_calls, 200,
        "thunk must invoke @tcir_jump once per recursive level"
    );
    assert_eq!(
        dropped_after - dropped_before,
        0,
        "H348/H387: 200-level register-form recursion must drop zero entries to the interpreter"
    );
    assert!(!lt.ctx.unwinding);
}

/// H448 / H475 (a, b, e): generated register-form code under `host_stack_floor`:
/// - (a) cross-form jump (`tr_A -> tm_B`) followed by 100-level recursion with an indirect jump
///   per level (`C -> thunk -> tcir_jump -> C`), asserting 0 refusals and 0 dropped entries,
/// - (b) `S` (middle-entered) tail-jumps to `G` and `G` calls `S` 100 levels deep (> 64),
/// - (e) an indirect jump (`tcir_jump`) BEFORE switching to a lower guest stack outside Win32 TEB
///   bounds, followed by 100-level recursion with an indirect jump per level, asserting 0 refusals
///   and 0 dropped entries.
#[test]
fn h448_generated_cross_form_cycle_and_lower_guest_stack_recursion() {
    use crate::tests_tcexec_fns::{assemble, blocks_of};
    use std::sync::atomic::AtomicUsize;
    let _serial = crate::tests_exec::serial();
    let host_row = crate::calls::Row::of(std::env::consts::ARCH).unwrap_or(&crate::calls::X86_64);

    // (a) A (primary) -> B's middle body (`tm_B`) -> C (recursive 100 levels via `thunk` ->
    //     `tcir_jump` back to C, > 64 indirect jumps).
    {
        let b_mid = at(1) + 1;
        let fa = b(move |a| a.jmp(b_mid as u64));
        let fb = b(|a| {
            a.nop()?;
            a.call(at(2) as u64)?;
            a.add(ebx, 1000)?;
            a.ret()
        });
        let fc = b(|a| {
            let mut done = a.create_label();
            a.test(edx, edx)?;
            a.jz(done)?;
            a.dec(edx)?;
            a.inc(ebx)?;
            a.call(at(3) as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let fthunk = b(|a| {
            a.mov(eax, dword_ptr(ecx))?;
            a.jmp(dword_ptr(eax + 8))
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let ra = install_leaf(&mut ctx, at(0), fa);
        let bytes_b = assemble(&fb, at(1), "h448_a_b");
        ctx.memory.bytes[at(1) as usize..][..bytes_b.len()].copy_from_slice(&bytes_b);
        let blocks_b = blocks_of(&bytes_b, at(1), &[b_mid]);
        let refs_b: Vec<_> = blocks_b.iter().map(|(p, v)| (*p, &v[..])).collect();
        let rb = crate::front::tcfn::lower(&crate::front::tcfn::form(at(1), &refs_b).unwrap()).0;
        let rc = install_leaf(&mut ctx, at(2), fc);
        let rt = install_leaf(&mut ctx, at(3), fthunk);
        let regions = vec![ra, rb, rc, rt];
        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
        plan.registers = Some(host_row);
        let resolve = |pc: u32| Some(format!("tcc_{:x}", if pc == b_mid { at(1) } else { pc }));
        let text: Vec<String> = regions
            .iter()
            .map(|r| {
                llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                    .1
                    .expect("native")
            })
            .collect();
        assert!(text[0].contains(&format!("@tm_{:x}(", at(1))));
        assert!(
            text[3].contains("@tcir_jump("),
            "H475(a): thunk must emit @tcir_jump:\n{}",
            text[3]
        );
        let stubs = crate::tests_tcexec_fns::stubs(&BTreeSet::new());
        let mut mods: Vec<&str> = text.iter().map(String::as_str).collect();
        mods.push(&stubs);
        let Some(m) =
            crate::tests_tcexec_fns::load_modules(&mods, "h448_a_cross_rec", &[CODE, at(2)])
        else {
            return;
        };
        static REC_A_PTR: AtomicUsize = AtomicUsize::new(0);
        REC_A_PTR.store(m.fns[1] as *const () as usize, Ordering::Release);
        fn dispatch_rec_a(ctx: &mut Context, entry: u32) -> u32 {
            let f: runtime::tcir::TFn =
                unsafe { std::mem::transmute(REC_A_PTR.load(Ordering::Acquire)) };
            runtime::tcir::enter(ctx, entry, at(2), f)
        }
        static FUNCS_A: &[(u32, runtime::FuncFn)] = &[(at(2), dispatch_rec_a)];
        ctx.funcs = runtime::CodeMap::made(FUNCS_A);
        init(&mut ctx, 0);
        ctx.memory.write::<u32>(DATA, DATA + 16);
        ctx.memory.write::<u32>(DATA + 16 + 8, at(2));
        ctx.cpu.regs.ecx = DATA;
        ctx.cpu.regs.edx = 100;
        ctx.cpu.regs.ebx = 0;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.host_stack_floor = 0;
        let refusals_before = runtime::host_stack_floor_refusals();
        let dropped_before = runtime::interp_api::dropped_entries();
        let mem = ctx.memory.base_ptr();
        let st = (&raw mut ctx.cpu) as *mut u8;
        let raw = unsafe { (m.fns[0])(st, mem, CODE) };
        assert_eq!(unpack(raw), (0, DONE), "H448/H475(a) must complete cleanly");
        assert_eq!(ctx.cpu.regs.ebx, 1100);
        assert_eq!(
            runtime::host_stack_floor_refusals(),
            refusals_before,
            "H475(a): 100-level cross-form + tcir_jump recursion must refuse nothing"
        );
        assert_eq!(
            runtime::interp_api::dropped_entries(),
            dropped_before,
            "H475(a): must drop zero entries to the interpreter"
        );
        assert!(!ctx.unwinding);
    }

    // (b) S (`tm_S`) tail-jumps to G (`tr_G`) and G calls S (`tm_S`) 100 levels deep (> 64).
    {
        let s_mid = at(0) + 1;
        let fn_s = b(|a| {
            let mut done = a.create_label();
            a.nop()?;
            a.test(edx, edx)?;
            a.jz(done)?;
            a.dec(edx)?;
            a.inc(ebx)?;
            a.jmp(at(1) as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let fn_g = b(move |a| {
            a.call(s_mid as u64)?;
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
        let bytes_s = assemble(&fn_s, at(0), "h448_b_s");
        ctx.memory.bytes[at(0) as usize..][..bytes_s.len()].copy_from_slice(&bytes_s);
        let blocks_s = blocks_of(&bytes_s, at(0), &[s_mid]);
        let refs_s: Vec<_> = blocks_s.iter().map(|(p, v)| (*p, &v[..])).collect();
        let rs = crate::front::tcfn::lower(&crate::front::tcfn::form(at(0), &refs_s).unwrap()).0;
        let rg = install_leaf(&mut ctx, at(1), fn_g);
        let regions = vec![rs, rg];
        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
        plan.registers = Some(host_row);
        let resolve = |pc: u32| Some(format!("tcc_{:x}", if pc == s_mid { at(0) } else { pc }));
        let text: Vec<String> = regions
            .iter()
            .map(|r| {
                llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                    .1
                    .expect("native")
            })
            .collect();
        assert!(text[0].contains(&format!("@tr_{:x}(", at(1))));
        assert!(text[1].contains(&format!("@tm_{:x}(", at(0))));
        let stubs = crate::tests_tcexec_fns::stubs(&BTreeSet::new());
        let mut mods: Vec<&str> = text.iter().map(String::as_str).collect();
        mods.push(&stubs);
        let Some(m) = crate::tests_tcexec_fns::load_modules(&mods, "h448_b_sg_cycle", &[at(1)])
        else {
            return;
        };
        init(&mut ctx, 0);
        ctx.cpu.regs.edx = 100;
        ctx.cpu.regs.ebx = 0;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.host_stack_floor = runtime::host_sp().saturating_sub(256 * 1024) as u64;
        let mem = ctx.memory.base_ptr();
        let st = (&raw mut ctx.cpu) as *mut u8;
        let raw = unsafe { (m.fns[0])(st, mem, at(1)) };
        assert_eq!(
            unpack(raw),
            (0, DONE),
            "H448(b): 100-level S->G->S cross-form cycle must complete cleanly"
        );
        assert_eq!(ctx.cpu.regs.ebx, 100);
        assert!(!ctx.unwinding);
    }

    // (e) Indirect jump (`tcir_jump`) BEFORE switching to a lower guest stack (`STACK - 0x40000`)
    //     outside Win32 TEB bounds (`[fs:8]..[fs:4]`), then recurse 100 levels with `tcir_jump`.
    {
        let entry_jump = b(|a| {
            a.mov(eax, dword_ptr(ecx))?;
            a.jmp(dword_ptr(eax + 4))
        });
        let switch_caller = b(|a| {
            a.mov(esi, esp)?;
            a.mov(esp, STACK - 0x40000)?;
            a.call(at(2) as u64)?;
            a.mov(esp, esi)?;
            a.ret()
        });
        let rec = b(|a| {
            let mut done = a.create_label();
            a.test(edx, edx)?;
            a.jz(done)?;
            a.dec(edx)?;
            a.inc(ebx)?;
            a.call(at(3) as u64)?;
            a.set_label(&mut done)?;
            a.ret()
        });
        let thunk = b(|a| {
            a.mov(eax, dword_ptr(ecx))?;
            a.jmp(dword_ptr(eax + 8))
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let r0 = install_leaf(&mut ctx, at(0), entry_jump);
        let r1 = install_leaf(&mut ctx, at(1), switch_caller);
        let r2 = install_leaf(&mut ctx, at(2), rec);
        let r3 = install_leaf(&mut ctx, at(3), thunk);
        let regions = vec![r0, r1, r2, r3];
        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
        plan.registers = Some(host_row);
        let resolve = |pc: u32| Some(format!("tcc_{pc:x}"));
        let text: Vec<String> = regions
            .iter()
            .map(|r| {
                llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                    .1
                    .expect("native")
            })
            .collect();
        assert!(text[0].contains("@tcir_jump("));
        assert!(text[3].contains("@tcir_jump("));
        let stubs = crate::tests_tcexec_fns::stubs(&BTreeSet::new());
        let mut mods: Vec<&str> = text.iter().map(String::as_str).collect();
        mods.push(&stubs);
        let Some(m) = crate::tests_tcexec_fns::load_modules(
            &mods,
            "h448_e_lower_stack_rec",
            &[CODE, at(1), at(2)],
        ) else {
            return;
        };
        static SW_PTR: AtomicUsize = AtomicUsize::new(0);
        static REC_PTR: AtomicUsize = AtomicUsize::new(0);
        SW_PTR.store(m.fns[1] as *const () as usize, Ordering::Release);
        REC_PTR.store(m.fns[2] as *const () as usize, Ordering::Release);
        fn dispatch_sw_e(ctx: &mut Context, entry: u32) -> u32 {
            let f: runtime::tcir::TFn =
                unsafe { std::mem::transmute(SW_PTR.load(Ordering::Acquire)) };
            runtime::tcir::enter(ctx, entry, at(1), f)
        }
        fn dispatch_rec_e(ctx: &mut Context, entry: u32) -> u32 {
            let f: runtime::tcir::TFn =
                unsafe { std::mem::transmute(REC_PTR.load(Ordering::Acquire)) };
            runtime::tcir::enter(ctx, entry, at(2), f)
        }
        static FUNCS_E: &[(u32, runtime::FuncFn)] =
            &[(at(1), dispatch_sw_e), (at(2), dispatch_rec_e)];
        ctx.funcs = runtime::CodeMap::made(FUNCS_E);
        init(&mut ctx, 0);
        // Vtable: +4 -> switch_caller (at(1)), +8 -> rec (at(2)).
        ctx.memory.write::<u32>(DATA, DATA + 16);
        ctx.memory.write::<u32>(DATA + 16 + 4, at(1));
        ctx.memory.write::<u32>(DATA + 16 + 8, at(2));
        // Populate Win32 TEB stack bounds around the original STACK so STACK - 0x40000 is outside.
        let teb = DATA + 0x100;
        ctx.cpu.regs.fs_base = teb;
        ctx.memory.write::<u32>(teb + 4, STACK + 0x1000);
        ctx.memory.write::<u32>(teb + 8, STACK - 0x1000);
        ctx.cpu.regs.ecx = DATA;
        ctx.cpu.regs.edx = 100;
        ctx.cpu.regs.ebx = 0;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.host_stack_floor = 0;
        let refusals_before = runtime::host_stack_floor_refusals();
        let dropped_before = runtime::interp_api::dropped_entries();
        let mem = ctx.memory.base_ptr();
        let st = (&raw mut ctx.cpu) as *mut u8;
        let raw = unsafe { (m.fns[0])(st, mem, CODE) };
        assert_eq!(
            unpack(raw),
            (0, DONE),
            "H448/H475(e): 100-level recursion after pre-switch jump + lower guest stack switch must complete cleanly"
        );
        assert_eq!(ctx.cpu.regs.ebx, 100);
        assert_eq!(ctx.cpu.regs.esp, STACK + 4);
        assert_eq!(
            runtime::host_stack_floor_refusals(),
            refusals_before,
            "H475(e): must refuse nothing across lower guest stack switch outside TEB bounds"
        );
        assert_eq!(
            runtime::interp_api::dropped_entries(),
            dropped_before,
            "H475(e): must drop zero entries to the interpreter"
        );
        assert!(!ctx.unwinding);
    }
}

/// 3523: two functions that jump to each other through pointers, without a return, 200,000 times.
/// Each jump whose target is known only at run time runs its target beneath the jumper's frame
/// (`tcir_jump`), so the host stack has to be bounded: at 1e092d3a6 this chain needed about 80 MB
/// and aborted. The test looks at the depth reached as well as at the values.
#[test]
fn long_chain_of_pointer_jumps_keeps_the_host_stack_bounded() {
    use std::sync::atomic::AtomicUsize;

    const PAIRS: u32 = 200_000;
    let _serial = crate::tests_exec::serial();
    let ping = b(|a| {
        let mut done = a.create_label();
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.dec(ecx)?;
        a.add(eax, 1)?;
        a.jmp(dword_ptr(ebx + 4))?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let pong = b(|a| {
        a.add(eax, 2)?;
        a.jmp(dword_ptr(ebx))
    });
    let Some(mut l) = link_native("pointer_jump_chain", vec![ping, pong], Default::default())
    else {
        return;
    };
    assert!(l.text.iter().all(|t| t.contains("@tcir_jump(")));

    static BODY: AtomicUsize = AtomicUsize::new(0);
    static LOWEST: AtomicUsize = AtomicUsize::new(usize::MAX);
    BODY.store(l.m.fns[0] as *const () as usize, Ordering::Release);
    LOWEST.store(usize::MAX, Ordering::Relaxed);
    fn ping_at(ctx: &mut Context, entry: u32) -> u32 {
        LOWEST.fetch_min(runtime::host_sp(), Ordering::Relaxed);
        let f: runtime::tcir::TFn = unsafe { std::mem::transmute(BODY.load(Ordering::Acquire)) };
        runtime::tcir::enter(ctx, entry, CODE, f)
    }
    fn pong_at(ctx: &mut Context, _: u32) -> u32 {
        ctx.cpu.regs.eax += 2;
        let to = ctx.memory.read::<u32>(ctx.cpu.regs.ebx);
        let word = unsafe { runtime::tcir::tcir_jump((&raw mut ctx.cpu) as *mut u8, to) };
        let (kind, pc) = unpack(word);
        if kind == runtime::exit_kind::EXIT_JUMP {
            ctx.unwinding = true;
        }
        pc
    }
    static FUNCS: &[(u32, runtime::FuncFn)] = &[(CODE, ping_at), (at(1), pong_at)];
    l.ctx.funcs = runtime::CodeMap::made(FUNCS);
    init(&mut l.ctx, 0);
    let regs = &mut l.ctx.cpu.regs;
    (regs.eax, regs.ebx, regs.ecx, regs.esp) = (0, DATA, PAIRS, STACK);
    l.ctx.memory.write::<u32>(DATA, CODE);
    l.ctx.memory.write::<u32>(DATA + 4, at(1));
    l.ctx.memory.write::<u32>(STACK, DONE);
    let top = runtime::host_sp();
    l.ctx.host_stack_floor = (top - 256 * 1024) as u64;
    let (mut pc, mut rounds) = (CODE, 0);
    while pc != DONE {
        l.ctx.unwinding = false;
        pc = FUNCS
            .iter()
            .find(|f| f.0 == pc)
            .expect("a function's start")
            .1(&mut l.ctx, pc);
        rounds += 1;
        assert!(rounds <= PAIRS, "no progress");
    }
    assert_eq!((l.ctx.cpu.regs.eax, l.ctx.cpu.regs.ecx), (3 * PAIRS, 0));
    let used = top - LOWEST.load(Ordering::Relaxed);
    assert!(
        rounds > 1 && used < 320 * 1024,
        "{rounds} rounds, {used} bytes"
    );
}
