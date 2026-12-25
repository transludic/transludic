//! interrupt::request_after_return as Context::enter_func takes it (issue 1531): the request
//! waits until the function enter_func entered has returned, then becomes a plain request
//! (max_depth 0), and the flag is gone. A nested enter_func takes it at its own return, the
//! semantics dos pace relies on (any trampoline return counts toward its deferral).
//!
//! An integration test, so its own process: it sets the interrupt bound, which every translated
//! call in a unit test running beside it would compare with.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::{CPU, Cont, ContFn, Context, FuncFn, Memory, interrupt};

const OUTER: u32 = 0x1000;
const INNER: u32 = 0x2000;
const RET: u32 = 0x3000;

/// The tests share the interrupt statics: one at a time.
static LOCK: Mutex<()> = Mutex::new(());
/// max_depth() as the fake functions saw it, at the points they record.
static SEEN_IN_CALLEE: AtomicU32 = AtomicU32::new(1);
static SEEN_AFTER_NESTED: AtomicU32 = AtomicU32::new(1);

/// The handler's request, made while the function enter_func entered runs.
fn requesting(_ctx: &mut Context, _entry: u32) -> u32 {
    interrupt::request_after_return();
    SEEN_IN_CALLEE.store(interrupt::max_depth(), Ordering::Relaxed);
    RET
}

/// A function that enters INNER through the trampoline, as a callback from a builtin would.
fn outer(ctx: &mut Context, _entry: u32) -> u32 {
    ctx.cont_pc = INNER;
    let _ = ctx.enter_func();
    SEEN_AFTER_NESTED.store(interrupt::max_depth(), Ordering::Relaxed);
    RET
}

fn after(_ctx: &mut Context) -> Cont {
    unreachable!("not run: enter_func only looks the return address up")
}

static FUNCS: [(u32, FuncFn); 2] = [(OUTER, outer), (INNER, requesting)];
static BLOCKS: [(u32, ContFn); 1] = [(RET, after)];

fn context() -> Context {
    Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x1_0000),
        runtime::CodeMap::made(&BLOCKS),
        runtime::CodeMap::made(&FUNCS),
    )
}

/// Back to no request, the bound restored.
fn reset() {
    interrupt::set_max_depth(u32::MAX);
}

fn quiet_context() -> Context {
    static NONE: [(u32, FuncFn); 1] = [(INNER, |_, _| RET)];
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x1_0000),
        runtime::CodeMap::made(&BLOCKS),
        runtime::CodeMap::made(&NONE),
    );
    ctx.cont_pc = INNER;
    ctx
}

#[test]
fn request_after_return_waits_for_the_entered_function() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset();
    let mut ctx = context();
    ctx.cont_pc = INNER;
    let cont = ctx.enter_func();
    assert_eq!(
        cont.0 as usize, after as ContFn as usize,
        "continues at the return address"
    );
    assert_ne!(
        SEEN_IN_CALLEE.load(Ordering::Relaxed),
        0,
        "no request while the entered function runs"
    );
    assert_eq!(interrupt::max_depth(), 0, "requested once it returned");

    // The flag was taken: the next entry, with nothing asked, requests nothing.
    reset();
    let mut quiet = quiet_context();
    let _ = quiet.enter_func();
    assert_ne!(interrupt::max_depth(), 0, "the flag is cleared when taken");
    reset();
}

#[test]
fn a_nested_enter_func_takes_it_at_its_own_return() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset();
    let mut ctx = context();
    ctx.cont_pc = OUTER;
    let _ = ctx.enter_func();
    assert_ne!(SEEN_IN_CALLEE.load(Ordering::Relaxed), 0);
    assert_eq!(
        SEEN_AFTER_NESTED.load(Ordering::Relaxed),
        0,
        "requested at the nested function's return, while the outer one still runs"
    );
    // serve at the outer return restored nothing yet: the request stands for the trampoline.
    assert_eq!(interrupt::max_depth(), 0);
    reset();
}

#[test]
fn quiet_returns_do_not_hide_a_later_request_from_another_thread() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset();
    let mut ctx = quiet_context();
    for _ in 0..4 {
        let _ = ctx.enter_func();
        assert_ne!(interrupt::max_depth(), 0);
    }
    std::thread::spawn(interrupt::request_after_return)
        .join()
        .unwrap();
    assert_ne!(interrupt::max_depth(), 0, "the request is deferred");
    let _ = ctx.enter_func();
    assert_eq!(interrupt::max_depth(), 0, "the next return takes it");
    reset();
    let _ = ctx.enter_func();
    assert_ne!(interrupt::max_depth(), 0, "no second request");
}

#[test]
fn served_preemption_can_request_a_second_interrupt_after_return() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    static RUNS: AtomicU32 = AtomicU32::new(0);
    interrupt::set_max_depth(13);
    interrupt::set_preempt_hook(|ctx| {
        assert_eq!(ctx.cont_pc, INNER);
        assert_eq!(
            interrupt::max_depth(),
            13,
            "restore the bound before the hook"
        );
        RUNS.fetch_add(1, Ordering::Relaxed);
        interrupt::request_after_return();
    });
    let mut ctx = quiet_context();
    interrupt::preempt();
    let _ = ctx.enter_func();
    assert_eq!(RUNS.load(Ordering::Relaxed), 1);
    assert_eq!(interrupt::max_depth(), 0, "request deferred until return");
    let _ = ctx.enter_func();
    assert_eq!(interrupt::max_depth(), 13);
    assert_eq!(RUNS.load(Ordering::Relaxed), 1, "take preemption only once");
    reset();
}
