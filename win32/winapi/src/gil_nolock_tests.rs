//! Issue 2011 (threads/PARALLEL.md stage 2): `dllexport(nolock)` builtins. With guest threads
//! in parallel, a builtin that touches only guest memory atomically, its own thread's state or
//! a host clock runs without the winapi lock, so it no longer waits behind another thread's long
//! builtin (Crysis 12-17, parallel: the render thread's DrawIndexedPrimitive held the lock while
//! other threads' GetCurrentThreadId and InterlockedExchangeAdd waited for it). A plain builtin
//! still waits; under turns both run as before.

use super::{Mode, mode};
use crate::kernel32::{InterlockedIncrement_stdcall, MulDiv_stdcall};
use crate::test_util::{STACK, context, in_own_process, push_call};
use runtime::Context;
use std::sync::mpsc;
use std::time::Duration;

// Exercise real wrappers so the test has no exports of its own. Both return 5.
const WORD: u32 = 0x3000;

/// Another thread holds the winapi lock (it entered a builtin) until the returned sender is
/// dropped or sent to.
fn hold_lock_elsewhere() -> (mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let (held_tx, held_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let h = std::thread::spawn(move || {
        let lock = super::enter("HoldingTest");
        held_tx.send(()).unwrap();
        let _ = go_rx.recv();
        drop(lock);
    });
    held_rx.recv().unwrap();
    (go_tx, h)
}

/// Call `f`'s builtin on its own thread: its eax, or None if it hasn't returned within `within`.
fn call_on_thread(
    f: fn(&mut Context) -> runtime::Cont,
    args: &'static [u32],
    within: Duration,
) -> (Option<u32>, mpsc::Receiver<u32>) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut ctx = context();
        ctx.memory.write::<u32>(WORD, 4);
        push_call(&mut ctx, args);
        f(&mut ctx);
        assert_eq!(ctx.cpu.regs.esp, STACK);
        let _ = tx.send(ctx.cpu.regs.eax);
    });
    (rx.recv_timeout(within).ok(), rx)
}

#[test]
fn nolock_builtin_runs_while_another_thread_holds_the_lock() {
    in_own_process(
        "gil::gil_nolock_tests::nolock_builtin_runs_while_another_thread_holds_the_lock",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
            assert_eq!(mode(), Mode::Parallel);
            let (go, holder) = hold_lock_elsewhere();
            let before = super::NOLOCK.load(std::sync::atomic::Ordering::Relaxed);
            let (nolock, _) = call_on_thread(
                InterlockedIncrement_stdcall,
                &[WORD],
                Duration::from_secs(10),
            );
            assert_eq!(nolock, Some(5), "the nolock builtin waited for the lock");
            assert!(super::NOLOCK.load(std::sync::atomic::Ordering::Relaxed) > before);
            // The plain builtin waits until the holder lets go.
            let (locked, rx) =
                call_on_thread(MulDiv_stdcall, &[10, 3, 6], Duration::from_millis(300));
            assert_eq!(locked, None, "the plain builtin ran without the lock");
            go.send(()).unwrap();
            holder.join().unwrap();
            assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(5));
        },
    );
}

#[test]
fn nolock_builtin_under_turns_is_a_plain_builtin() {
    in_own_process(
        "gil::gil_nolock_tests::nolock_builtin_under_turns_is_a_plain_builtin",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::set_var("THESEUS_THREADS", "turn") };
            assert_eq!(mode(), Mode::Turn);
            let mut ctx = context();
            ctx.memory.write::<u32>(WORD, 4);
            push_call(&mut ctx, &[WORD]);
            InterlockedIncrement_stdcall(&mut ctx);
            assert_eq!(ctx.cpu.regs.esp, STACK);
            assert_eq!(ctx.cpu.regs.eax, 5);
            assert_eq!(super::NOLOCK.load(std::sync::atomic::Ordering::Relaxed), 0);
        },
    );
}
