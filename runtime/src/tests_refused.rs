//! Builtins at the depth bound (or with an interrupt pending), where a translated function would
//! be refused: one that is called runs as from any other call, with its caller's address, its
//! arguments popped and its `redirect` followed; one that code returned to is only gone to,
//! although both are in the same table (issue 3048).

use crate::{CodeMap, Cont, Context, FuncFn, RETURN_FROM_X86_ADDR32};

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
    ctx.funcs = CodeMap::made(&FUNCS);
    ctx.blocks = CodeMap::made(&[
        (BUILTIN, builtin),
        (CALLS_BACK, calls_back),
        (REDIRECTS, redirects),
        (CONTINUATION, continuation),
        (RETURN_FROM_X86_ADDR32, marker),
    ]);
    ctx.cpu.regs.esp = STACK;
    ctx.cpu.regs.edx = edx;
    ctx.depth = if at_bound { u32::MAX } else { 0 };
    let depth = ctx.depth;
    let f = ctx.indirect32(f);
    ctx.call32_x86(f, vec![]);
    assert_eq!(ctx.cpu.regs.esp, STACK);
    assert_eq!(ctx.redirect, 0, "nothing left over");
    assert_eq!(ctx.depth, depth);
    ctx
}

#[test]
fn a_builtin_at_the_bound_is_called_with_its_caller() {
    for at_bound in [false, true] {
        let ctx = run(FUNC, BUILTIN, at_bound);
        assert_eq!(ctx.cpu.regs.eax, AFTER + 5, "at the bound: {at_bound}");
    }
}

#[test]
fn a_builtin_at_the_bound_redirects() {
    for at_bound in [false, true] {
        let ctx = run(FUNC, REDIRECTS, at_bound);
        assert_eq!(ctx.cpu.regs.ebx, 1, "at the bound: {at_bound}");
    }
}

/// The same inside a callback: the outer call goes on with its own caller.
#[test]
fn a_callback_at_the_bound_calls_too() {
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

/// Called in its place at the bound: dispatch hands back where it returned to, never the
/// builtin's own address, which the trampoline would take for a place code returned to.
#[test]
fn a_builtin_at_the_bound_is_not_handed_back() {
    let mut ctx = crate::test_context();
    ctx.blocks = CodeMap::made(&[(BUILTIN, builtin), (RETURN_FROM_X86_ADDR32, marker)]);
    ctx.cpu.regs.esp = STACK;
    ctx.depth = u32::MAX;
    ctx.push32(5);
    ctx.push32(AFTER);
    assert_eq!(ctx.dispatch(BUILTIN), AFTER);
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.esp), (AFTER + 5, STACK));
}
