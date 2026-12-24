//! Calls of builtins where a translated function's would be refused (deusex-web issue 3048): at
//! the depth bound, with an interrupt requested since the outermost trampoline last looked, and
//! with both. A builtin is then called in its place (runtime machine.rs `run_builtin`), the
//! interrupt served first, and must see and do what it does from any other call: its caller's
//! address, its arguments popped, its `redirect` followed (RaiseException, longjmp, a throw).
//!
//! One source, run on wasm by ../../tcexec_wasm.mjs (`tcx_bound`) and natively by
//! runtime/tests/builtin_at_bound.rs. The program calls as compiled code does, through
//! `tcir_dispatch`, and its two loops go round with a request before every call.

use runtime::tcir::tcir_dispatch;
use runtime::{CPU, Cont, ContFn, Context, FuncFn, Memory, RETURN_FROM_X86_ADDR32, interrupt};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Calls the builtin in edx ecx times, then returns.
const LOOP: u32 = 0x1000;
/// Where each of those calls returns to.
const NEXT: u32 = 0x1010;
/// A handler or a longjmp's target: the loop goes on there.
const LANDING: u32 = 0x1020;
/// What a builtin and the interrupt's handler call back.
const CALLBACK: u32 = 0x1030;
const CALLBACK_NEXT: u32 = 0x1040;

const PLAIN: u32 = 0x2000;
const REDIRECTS: u32 = 0x2010;
const CALLS_BACK: u32 = 0x2020;
const STACK: u32 = 0x8000;

const BOUND: u32 = 4;
const ROUNDS: u32 = 3;

static PENDING: AtomicU32 = AtomicU32::new(0);
static SERVED: AtomicU32 = AtomicU32::new(0);
static ENTERED: AtomicU32 = AtomicU32::new(0);
static CALLED: AtomicU32 = AtomicU32::new(0);
static CALLBACKS: AtomicU32 = AtomicU32::new(0);

/// A timer's: it runs guest code, at the call it interrupted.
fn handler(ctx: &mut Context) {
    SERVED.fetch_add(1, Relaxed);
    assert_eq!(
        top(ctx),
        NEXT,
        "served at the call, its return address pushed"
    );
    call_back(ctx);
}

fn top(ctx: &Context) -> u32 {
    ctx.memory.read::<u32>(ctx.cpu.regs.esp)
}

fn call_back(ctx: &mut Context) {
    let before = CALLBACKS.load(Relaxed);
    let caller = ctx.cpu.regs.eip_context;
    let f = ctx.indirect32(CALLBACK);
    ctx.call32_x86(f, vec![]);
    ctx.cpu.regs.eip_context = caller;
    assert_eq!(
        CALLBACKS.load(Relaxed),
        before + 1,
        "the callback ran, once"
    );
}

/// A stdcall builtin of one argument: eax = its caller's address + the argument.
fn plain(ctx: &mut Context) -> Cont {
    assert_eq!(ctx.pop32(), RETURN_FROM_X86_ADDR32, "called, not jumped to");
    let arg = ctx.pop32();
    ctx.cpu.regs.eax = ctx.cpu.regs.eip_context + arg;
    CALLED.fetch_add(1, Relaxed);
    Cont(Context::return_from_x86, 0)
}

fn redirects(ctx: &mut Context) -> Cont {
    let r = plain(ctx);
    ctx.redirect = LANDING;
    r
}

fn calls_back(ctx: &mut Context) -> Cont {
    call_back(ctx);
    plain(ctx)
}

fn marker(ctx: &mut Context) -> Cont {
    ctx.return_from_x86()
}

/// A call as compiled code makes it: the return address where it was `next`, else None with the
/// address to hand up.
fn call(ctx: &mut Context, target: u32, arg: u32, next: u32) -> Result<(), u32> {
    ctx.push32(arg);
    ctx.push32(next);
    ctx.depth += 1;
    let st = &raw mut *ctx;
    // SAFETY: `st` is the Context's `cpu`, and the Context isn't used until the call is back.
    let r = unsafe { tcir_dispatch((&raw mut (*st).cpu).cast(), target) };
    ctx.depth -= 1;
    if r == next {
        return Ok(());
    }
    ctx.unwinding = true;
    Err(r)
}

fn program(ctx: &mut Context, pc: u32) -> u32 {
    if ctx.depth >= interrupt::max_depth() {
        return pc;
    }
    if pc == CALLBACK {
        // (A callback's own calls are at the bound again where its caller's were.)
        CALLBACKS.fetch_add(1, Relaxed);
        if let Err(r) = call(ctx, PLAIN, 7, CALLBACK_NEXT) {
            return r;
        }
        assert_eq!(ctx.cpu.regs.eax, CALLBACK_NEXT + 7);
        CALLED.fetch_sub(1, Relaxed);
        return ctx.pop32();
    }
    ENTERED.fetch_add(1, Relaxed);
    if pc == LANDING {
        assert_eq!(ctx.cpu.regs.eax, NEXT + 5, "the builtin's caller");
        ctx.cpu.regs.ecx -= 1;
    }
    while ctx.cpu.regs.ecx != 0 {
        if PENDING.load(Relaxed) != 0 {
            interrupt::request();
        }
        ctx.cpu.regs.eax = 0;
        if let Err(r) = call(ctx, ctx.cpu.regs.edx, 5, NEXT) {
            return r;
        }
        assert_eq!(ctx.cpu.regs.eax, NEXT + 5, "the builtin's caller");
        ctx.cpu.regs.ecx -= 1;
    }
    ctx.pop32()
}

static FUNCS: [(u32, FuncFn); 5] = [
    (LOOP, program),
    (NEXT, program),
    (LANDING, program),
    (CALLBACK, program),
    (CALLBACK_NEXT, program),
];
static BLOCKS: [(u32, ContFn); 4] = [
    (PLAIN, plain),
    (REDIRECTS, redirects),
    (CALLS_BACK, calls_back),
    (RETURN_FROM_X86_ADDR32, marker),
];

/// Every case, in `memory` (64 KiB or more): a panic for a wrong one, else how many there were.
pub fn cases(memory: Memory<'static>) -> u32 {
    interrupt::set_handler(handler);
    interrupt::set_max_depth(BOUND);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        runtime::CodeMap::made(&BLOCKS),
        runtime::CodeMap::made(&FUNCS),
    );
    let mut n = 0;
    for builtin in [PLAIN, REDIRECTS, CALLS_BACK] {
        for (depth, pending) in [(0, 0), (BOUND, 0), (0, 1), (BOUND, 1)] {
            let what = format!("builtin {builtin:#x}, depth {depth}, interrupt {pending}");
            for count in [&SERVED, &ENTERED, &CALLED, &CALLBACKS] {
                count.store(0, Relaxed);
            }
            PENDING.store(pending, Relaxed);
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.ecx = ROUNDS;
            ctx.cpu.regs.edx = builtin;
            ctx.depth = depth;
            let f = ctx.indirect32(LOOP);
            ctx.call32_x86(f, vec![]);
            assert_eq!(ctx.cpu.regs.ecx, 0, "{what}: every round");
            assert_eq!(ctx.cpu.regs.esp, STACK, "{what}");
            assert_eq!(ctx.redirect, 0, "{what}: no transfer left over");
            assert_eq!(ctx.depth, depth, "{what}");
            assert_eq!(interrupt::max_depth(), BOUND, "{what}: nothing pending");
            assert_eq!(CALLED.load(Relaxed), ROUNDS, "{what}: called once a round");
            assert_eq!(SERVED.load(Relaxed), pending * ROUNDS, "{what}: served");
            // The caller's frame stays, unless the builtin goes elsewhere itself.
            let unwound = if builtin == REDIRECTS { ROUNDS } else { 0 };
            assert_eq!(ENTERED.load(Relaxed), 1 + unwound, "{what}: unwound");
            n += 1;
        }
    }
    interrupt::set_max_depth(u32::MAX);
    n
}
