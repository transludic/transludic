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
/// A continuation builtin that guest code returns to: its own Cont says where to go on.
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

/// H20: Catching an exception sets `ctx.jump_frame` to the catching frame; once the jump lands,
/// `ctx.jump_frame` must be cleared so a later callback performing a `longjmp` within itself is
/// judged by its own `esp` rather than the stale outer `jump_frame`.
#[cfg(all(
    not(target_family = "wasm"),
    not(any(feature = "guest-fold", feature = "null_page_check"))
))]
#[test]
fn h20_stale_jump_frame_does_not_corrupt_later_in_callback_longjmp() {
    const MAIN: u32 = 0x3000;
    const EXCEPT_LAND: u32 = 0x3010;
    const CB_ENTRY: u32 = 0x3020;
    const CB_LONGJMP_LAND: u32 = 0x3030;
    const RAISE_EXCEPT: u32 = 0x3100;
    const RUN_CALLBACK: u32 = 0x3110;
    const DO_INNER_LONGJMP: u32 = 0x3120;

    fn raise_except(ctx: &mut Context) -> Cont {
        assert_eq!(ctx.pop32(), RETURN_FROM_X86_ADDR32);
        // Simulate `_except_handler3` redirecting to MAIN's `__except` block with `jump_frame`
        // set to MAIN's frame (higher on the stack than the later callback's `target_esp`).
        ctx.jump_frame = STACK - 4;
        ctx.redirect = EXCEPT_LAND;
        Cont(Context::return_from_x86, 0)
    }

    fn run_callback(ctx: &mut Context) -> Cont {
        assert_eq!(ctx.pop32(), RETURN_FROM_X86_ADDR32);
        // Reserve stack space below MAIN so the callback's `target_esp` is strictly below the
        // earlier caught exception's `jump_frame` (`STACK - 4`).
        ctx.cpu.regs.esp -= 0x40;
        let saved_esp = ctx.cpu.regs.esp;
        let cb = ctx.indirect32(CB_ENTRY);
        ctx.call32_x86(cb, vec![]);
        assert_eq!(ctx.cpu.regs.esp, saved_esp);
        assert_eq!(ctx.cpu.regs.eax, 0xbeef);
        ctx.cpu.regs.esp += 0x40;
        ctx.cpu.regs.eax = 0x1234;
        Cont(Context::return_from_x86, 0)
    }

    fn do_inner_longjmp(ctx: &mut Context) -> Cont {
        assert_eq!(ctx.pop32(), RETURN_FROM_X86_ADDR32);
        // Longjmp that stays INSIDE the callback (esp below callback's `target_esp`, i.e.
        // restoring to CB_ENTRY's local frame, NOT above `target_esp`).
        ctx.cpu.regs.esp += 8;
        ctx.redirect = CB_LONGJMP_LAND;
        Cont(Context::return_from_x86, 0)
    }

    fn guest_fn(ctx: &mut Context, pc: u32) -> u32 {
        match pc {
            MAIN => {
                // Step 1: catch an exception that sets `jump_frame = STACK - 4` and lands at
                // `EXCEPT_LAND`.
                ctx.push32(0xdead_0001);
                let r = ctx.dispatch(RAISE_EXCEPT);
                assert!(ctx.unwinding);
                r
            }
            EXCEPT_LAND => {
                // The exception has landed: `jump_frame` must already be cleared!
                assert_eq!(
                    ctx.jump_frame, 0,
                    "enter_func must clear jump_frame when jump lands"
                );
                // Step 2: invoke a callback via `tcir::enter` + `tcir_call` (arming
                // `callback_unwind_depth > 0`) that performs a `longjmp` WITHIN itself.
                ctx.push32(0xdead_0002);
                unsafe extern "C-unwind" fn enter_cb(st: *mut u8, _: *mut u8, _: u32) -> u64 {
                    let w = unsafe { crate::tcir::tcir_call(st, RUN_CALLBACK) };
                    let (kind, ret_pc) = crate::exit_kind::unpack(w);
                    assert_eq!(
                        kind,
                        crate::exit_kind::EXIT_RET,
                        "in-callback longjmp must NOT unwind callback via CallbackJump (got kind={kind}, pc={ret_pc:#x})"
                    );
                    assert_eq!(ret_pc, 0xdead_0002);
                    w
                }
                let ret_pc = crate::tcir::enter(ctx, 0x3301, 0x3301, enter_cb);
                assert_eq!(ret_pc, 0xdead_0002);
                ctx.pop32()
            }
            CB_ENTRY => {
                // Allocate local frame inside callback, then call inner longjmp builtin.
                ctx.cpu.regs.esp -= 16;
                ctx.push32(0xdead_0003);
                let r = ctx.dispatch(DO_INNER_LONGJMP);
                assert!(ctx.unwinding);
                r
            }
            CB_LONGJMP_LAND => {
                // Landed inside the callback after inner longjmp: tear down remaining local frame
                // (16 - 8 = 8 bytes) and return normally to `call32_x86`.
                ctx.cpu.regs.esp += 8;
                ctx.cpu.regs.eax = 0xbeef;
                ctx.pop32()
            }
            _ => panic!("unexpected pc {pc:#x}"),
        }
    }

    static H20_FUNCS: [(u32, FuncFn); 4] = [
        (MAIN, guest_fn),
        (EXCEPT_LAND, guest_fn),
        (CB_ENTRY, guest_fn),
        (CB_LONGJMP_LAND, guest_fn),
    ];

    let mut ctx = crate::test_context();
    ctx.funcs = CodeMap::made(&H20_FUNCS);
    ctx.blocks = CodeMap::made(&[
        (RAISE_EXCEPT, raise_except),
        (RUN_CALLBACK, run_callback),
        (DO_INNER_LONGJMP, do_inner_longjmp),
        (RETURN_FROM_X86_ADDR32, marker),
    ]);
    ctx.cpu.regs.esp = STACK;
    let entry = ctx.indirect32(MAIN);
    ctx.call32_x86(entry, vec![]);
    assert_eq!(ctx.cpu.regs.esp, STACK);
    assert_eq!(ctx.cpu.regs.eax, 0x1234);
    assert_eq!(ctx.jump_frame, 0);
}

/// H42 + H20: When a callback unwinds via `CallbackJump`, `catch_callback_jump` restores
/// `ctx.depth` and clears `ctx.jump_frame`.
#[cfg(all(
    not(target_family = "wasm"),
    not(any(feature = "guest-fold", feature = "null_page_check"))
))]
#[test]
fn h42_catch_callback_jump_restores_depth_and_clears_jump_frame() {
    const CB: u32 = 0x3200;
    const TARGET: u32 = 0x3210;
    const BUILTIN_CB: u32 = 0x3220;

    fn builtin_cb(ctx: &mut Context) -> Cont {
        assert_eq!(ctx.pop32(), RETURN_FROM_X86_ADDR32);
        // Simulate nested guest frames that leave `ctx.depth` elevated when `CallbackJump` unwinds.
        ctx.depth += 5;
        let f = ctx.indirect32(CB);
        ctx.call32_x86(f, vec![]);
        unreachable!("CallbackJump must unwind builtin_cb");
    }

    fn cb_fn(ctx: &mut Context, pc: u32) -> u32 {
        assert_eq!(pc, CB);
        // Jump to outer frame above callback's `target_esp` using `jump_frame`.
        ctx.jump_frame = STACK;
        ctx.unwinding = true;
        ctx.jumped = true;
        TARGET
    }

    static FNS: [(u32, FuncFn); 2] = [(CB, cb_fn), (TARGET, cb_fn)];
    let mut ctx = crate::test_context();
    ctx.funcs = CodeMap::made(&FNS);
    ctx.blocks = CodeMap::made(&[(BUILTIN_CB, builtin_cb), (RETURN_FROM_X86_ADDR32, marker)]);
    ctx.cpu.regs.esp = STACK - 0x20;
    ctx.stack_top = STACK;
    ctx.depth = 3;
    ctx.push32(0xdead_0004);
    unsafe extern "C-unwind" fn enter_tramp(st: *mut u8, _: *mut u8, _: u32) -> u64 {
        let w = unsafe { crate::tcir::tcir_call(st, BUILTIN_CB) };
        assert_eq!(
            crate::exit_kind::unpack(w),
            (crate::exit_kind::EXIT_JUMP, TARGET)
        );
        crate::exit_kind::pack(crate::exit_kind::EXIT_RET, TARGET)
    }
    let pc = crate::tcir::enter(&mut ctx, 0x3300, 0x3300, enter_tramp);
    assert_eq!(pc, TARGET);
    assert_eq!(ctx.depth, 3, "ctx.depth must be restored on CallbackJump");
    assert_eq!(
        ctx.jump_frame, 0,
        "ctx.jump_frame must be cleared on CallbackJump"
    );
    assert_eq!(ctx.callback_unwind_depth, 0);
}

/// F1 (R4 / R14): A function refused by tc IR runs in the interpreter via
/// `runtime::interp_api::refused` on both 32-bit Windows and flat-DOS targets, staying in the
/// interpreter across internal loops/branches (`is_dropped_row`), calling compiled helpers
/// through `FUNCS`, and returning the exact result without requiring `add_code_range`.
#[cfg(feature = "interp")]
#[test]
fn f1_refused_function_runs_in_interpreter_win32_and_flat_dos() {
    use std::sync::atomic::{AtomicU32, Ordering};

    const REFUSED_ENTRY: u32 = 0x4000;
    const REFUSED_LOOP: u32 = 0x4002;
    const COMPILED_HELPER: u32 = 0x4100;

    static HELPER_CALLS: AtomicU32 = AtomicU32::new(0);

    // Compiled helper: eax += 10, sets CF (testing flag preservation for flat DOS), returns.
    fn compiled_helper(ctx: &mut Context, _entry: u32) -> u32 {
        HELPER_CALLS.fetch_add(1, Ordering::Relaxed);
        ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_add(10);
        ctx.cpu.flags.insert(crate::Flags::CF);
        ctx.pop32()
    }

    // Machine code at 0x4000 (refused function with internal loop + call to compiled helper):
    //   4000: 31 c0              xor eax, eax
    //   4002: e8 f9 00 00 00     call 0x4100        ; next = 0x4007, rel32 = 0x4100 - 0x4007 = 0xf9
    //   4007: 49                 dec ecx
    //   4008: 75 f8              jne 0x4002         ; next = 0x400a, rel8 = 0x4002 - 0x400a = -8 (0xf8)
    //   400a: c3                 ret
    let code: [u8; 11] = [
        0x31, 0xc0, 0xe8, 0xf9, 0x00, 0x00, 0x00, 0x49, 0x75, 0xf8, 0xc3,
    ];

    static FNS: [(u32, FuncFn); 3] = [
        (REFUSED_ENTRY, crate::interp_api::refused),
        (REFUSED_LOOP, crate::interp_api::refused),
        (COMPILED_HELPER, compiled_helper),
    ];

    for with_df in [false, true] {
        HELPER_CALLS.store(0, Ordering::Relaxed);
        let mut ctx = crate::test_context();
        ctx.funcs = CodeMap::made(&FNS);
        ctx.blocks = CodeMap::made(&[(RETURN_FROM_X86_ADDR32, marker)]);
        ctx.memory.bytes[REFUSED_ENTRY as usize..REFUSED_ENTRY as usize + code.len()]
            .copy_from_slice(&code);
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.ecx = 4;
        if with_df {
            // Flat-DOS style: DF = 1 preserved across refused function and return.
            ctx.cpu.flags.insert(crate::Flags::DF);
        }
        // Notice: `add_code_range` is NOT called; `refused` must still run without `accepts()`.
        let entry = ctx.indirect32(REFUSED_ENTRY);
        ctx.call32_x86(entry, vec![]);
        assert_eq!(ctx.cpu.regs.eax, 40, "with_df={with_df}");
        assert_eq!(ctx.cpu.regs.ecx, 0, "with_df={with_df}");
        assert_eq!(HELPER_CALLS.load(Ordering::Relaxed), 4, "with_df={with_df}");
        assert_eq!(ctx.cpu.regs.esp, STACK, "with_df={with_df}");
        assert!(
            ctx.cpu.flags.contains(crate::Flags::CF),
            "CF from compiled helper preserved through refused function (with_df={with_df})"
        );
        assert_eq!(
            ctx.cpu.flags.contains(crate::Flags::DF),
            with_df,
            "DF preserved across refused function (with_df={with_df})"
        );
    }
}
