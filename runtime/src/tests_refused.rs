//! What the trampoline does with the address dispatch hands back (`Context::resume`): a builtin
//! whose call was refused (at the depth bound, or for an interrupt) is called; an address code
//! returned to is only gone to, although both are in the same table.

use crate::{Cont, Context, FuncFn, RETURN_FROM_X86_ADDR32};

/// A function, which calls the builtin and goes on at AFTER.
const FUNC: u32 = 0x1000;
const AFTER: u32 = 0x1010;
/// A function that returns to CONTINUATION.
const RETURNS: u32 = 0x1020;
/// A function whose builtin calls it back.
const CALLED_BACK: u32 = 0x1030;
const BUILTIN: u32 = 0x2000;
const CALLS_BACK: u32 = 0x2010;
const REDIRECTS: u32 = 0x2020;
/// As winapi's SEH_AFTER_HANDLER: code returns to it, and its own Cont says where to go on.
const CONTINUATION: u32 = 0x2030;
const STACK: u32 = 0x8000;

fn marker(ctx: &mut Context) -> Cont {
    ctx.return_from_x86()
}

/// A raw builtin of one stdcall argument: eax = its caller's address + the argument.
fn builtin(ctx: &mut Context) -> Cont {
    assert_eq!(ctx.pop32(), RETURN_FROM_X86_ADDR32, "called, not jumped to");
    let arg = ctx.pop32();
    ctx.cpu.regs.eax = ctx.cpu.regs.eip_context + arg;
    Cont(Context::return_from_x86, 0)
}

/// Calls CALLED_BACK (which calls BUILTIN), then returns as `builtin` does. Its caller is still
/// its caller although the callback made calls.
fn calls_back(ctx: &mut Context) -> Cont {
    let caller = ctx.cpu.regs.eip_context;
    let f = ctx.indirect32(CALLED_BACK);
    ctx.call32_x86(f, vec![]);
    assert_eq!(ctx.cpu.regs.eax, AFTER + 5, "the callback's call");
    ctx.cpu.regs.eip_context = caller;
    builtin(ctx)
}

/// Goes on at CONTINUATION, its argument popped, as an exception's dispatch does at a handler.
fn redirects(ctx: &mut Context) -> Cont {
    builtin(ctx);
    ctx.redirect = CONTINUATION;
    Cont(Context::return_from_x86, 0)
}

/// Nothing to pop: it goes on at AFTER.
fn continuation(ctx: &mut Context) -> Cont {
    ctx.cpu.regs.ebx += 1;
    ctx.indirect32(AFTER)
}

/// Calls the builtin in edx with 5, as tc's IR mode calls an import.
fn func(ctx: &mut Context, pc: u32) -> u32 {
    if ctx.depth >= crate::max_depth() {
        return pc;
    }
    let target = match pc {
        FUNC => ctx.cpu.regs.edx,
        CALLED_BACK => BUILTIN,
        RETURNS => {
            ctx.cpu.regs.eax = 1;
            return CONTINUATION;
        }
        _ => return ctx.pop32(),
    };
    ctx.push32(5);
    ctx.push32(AFTER);
    ctx.depth += 1;
    let r = ctx.dispatch(target);
    ctx.depth -= 1;
    if r != AFTER {
        ctx.unwinding = true;
        return r;
    }
    ctx.pop32()
}

static FUNCS: [(u32, FuncFn); 4] = [
    (FUNC, func),
    (AFTER, func),
    (RETURNS, func),
    (CALLED_BACK, func),
];

/// Call `f` from the host with `edx`, its calls at the bound (u32::MAX here) or not.
fn run(f: u32, edx: u32, at_bound: bool) -> Context {
    let mut ctx = crate::test_context();
    ctx.funcs = &FUNCS;
    ctx.blocks = &[
        (BUILTIN, builtin),
        (CALLS_BACK, calls_back),
        (REDIRECTS, redirects),
        (CONTINUATION, continuation),
        (RETURN_FROM_X86_ADDR32, marker),
    ];
    ctx.cpu.regs.esp = STACK;
    ctx.cpu.regs.edx = edx;
    ctx.depth = if at_bound { u32::MAX } else { 0 };
    let depth = ctx.depth;
    let f = ctx.indirect32(f);
    ctx.call32_x86(f, vec![]);
    assert_eq!(ctx.cpu.regs.esp, STACK);
    assert_eq!((ctx.redirect, ctx.refused), (0, 0), "nothing left over");
    assert_eq!(ctx.depth, depth);
    ctx
}

#[test]
fn a_refused_builtin_is_called_with_its_caller() {
    for at_bound in [false, true] {
        let ctx = run(FUNC, BUILTIN, at_bound);
        assert_eq!(ctx.cpu.regs.eax, AFTER + 5, "at the bound: {at_bound}");
    }
}

#[test]
fn a_refused_builtin_redirects() {
    for at_bound in [false, true] {
        let ctx = run(FUNC, REDIRECTS, at_bound);
        assert_eq!(ctx.cpu.regs.ebx, 1, "at the bound: {at_bound}");
    }
}

/// The call refused inside the callback is made by the callback's trampoline, and the outer one
/// goes on with its own.
#[test]
fn a_refusal_in_a_callback_stays_there() {
    for at_bound in [false, true] {
        let ctx = run(FUNC, CALLS_BACK, at_bound);
        assert_eq!(ctx.cpu.regs.eax, AFTER + 5, "at the bound: {at_bound}");
    }
}

/// A builtin that code returned to isn't called: it runs as it is, and its Cont counts.
#[test]
fn a_continuation_is_not_called() {
    for at_bound in [false, true] {
        let ctx = run(RETURNS, 0, at_bound);
        assert_eq!(ctx.cpu.regs.ebx, 1, "at the bound: {at_bound}");
        assert_eq!(ctx.cpu.regs.eax, 1);
    }
}

/// The note is for the address handed back only, and for one trampoline step only.
#[test]
fn a_refusal_is_noted_for_one_step() {
    let mut ctx = crate::test_context();
    ctx.blocks = &[(BUILTIN, builtin), (CONTINUATION, continuation)];
    let raw = |c: Cont| c.1 == 0;
    ctx.cpu.regs.esp = STACK;
    // Refused, but control came back elsewhere (an unwind): the note is gone afterwards.
    ctx.depth = u32::MAX;
    assert_eq!(ctx.dispatch(BUILTIN), BUILTIN);
    assert!(raw(ctx.resume(CONTINUATION)));
    assert!(raw(ctx.resume(BUILTIN)));
    // Refused and handed back: called, once.
    assert_eq!(ctx.dispatch(BUILTIN), BUILTIN);
    let c = ctx.resume(BUILTIN);
    assert!(std::ptr::fn_addr_eq(
        c.0,
        Context::enter_func as crate::ContFn
    ));
    assert_eq!(c.1, BUILTIN);
    assert!(raw(ctx.resume(BUILTIN)));
}
