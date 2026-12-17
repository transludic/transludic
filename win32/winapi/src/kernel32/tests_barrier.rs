//! Synchronization barriers (Windows 8: InitializeSynchronizationBarrier,
//! EnterSynchronizationBarrier, DeleteSynchronizationBarrier), missing before. Expected values
//! from Wine's kernel32 tests sync.c test_barrier (3168-3390), which pass on Windows: the
//! argument checks (3194-3257), every thread of a round sees all of them counted in when it
//! leaves (3157), one TRUE per round (3362), and DeleteSynchronizationBarrier waits for a
//! thread in the barrier that entered without NO_DELETE (3324-3331, 3352-3362).

use super::*;
use crate::test_util::{context, in_own_process};
use std::sync::atomic::{AtomicU32, Ordering};

const ERROR_INVALID_PARAMETER: u32 = 87;
const NO_DELETE: u32 = 4;
const BARRIER: u32 = 0x3000;
const COUNT: u32 = 0x3100;
const TRUE_RETS: u32 = 0x3104;
const SEEN_ALL: u32 = 0x3108;

/// Run `f` on a new guest thread (id `tid`) sharing `ctx`'s memory.
fn spawn(
    ctx: &mut runtime::Context,
    tid: u32,
    f: impl FnOnce(&mut runtime::Context) + Send + 'static,
) {
    let mem = ctx.memory.unsafe_clone();
    let ticket = crate::gil::thread_created();
    std::thread::spawn(move || {
        crate::gil::thread_body(ticket, move || {
            let mut t = context();
            t.memory = mem;
            t.thread_id = tid;
            f(&mut t);
        });
    });
}

/// Sleep (handing the turn over) until `done` is true, up to ~2 s.
fn wait_for(
    ctx: &mut runtime::Context,
    mut done: impl FnMut(&mut runtime::Context) -> bool,
) -> bool {
    for _ in 0..200 {
        if done(ctx) {
            return true;
        }
        Sleep(ctx, 10);
    }
    done(ctx)
}

#[test]
fn barrier_arguments() {
    let mut ctx = context();
    let init = |ctx: &mut runtime::Context, b: u32, n: i32, spin: i32| {
        SetLastError(ctx, 0xdeadbeef);
        let ok = InitializeSynchronizationBarrier(ctx, b, n, spin);
        (ok, GetLastError(ctx))
    };
    // sync.c 3194-3197, 3227-3245: valid counts succeed and leave the last error alone.
    assert_eq!(init(&mut ctx, BARRIER, 1, -1), (true, 0xdeadbeef));
    assert_eq!(init(&mut ctx, BARRIER, 1, i32::MAX), (true, 0xdeadbeef));
    assert_eq!(init(&mut ctx, BARRIER, i32::MAX, 0), (true, 0xdeadbeef));
    // sync.c 3204-3225: NULL, a thread count <= 0, a spin count below -1.
    for (b, n, spin) in [
        (0, 1, -1),
        (BARRIER, -2, -1),
        (BARRIER, 1, -2),
        (BARRIER, 0, -1),
    ] {
        assert_eq!(
            init(&mut ctx, b, n, spin),
            (false, ERROR_INVALID_PARAMETER),
            "{b:#x} {n} {spin}"
        );
    }
    // sync.c 3242-3259: a one-thread barrier lets each entry through with TRUE.
    assert_eq!(init(&mut ctx, BARRIER, 1, -1), (true, 0xdeadbeef));
    for _ in 0..2 {
        SetLastError(&mut ctx, 0xdeadbeef);
        assert!(EnterSynchronizationBarrier(&mut ctx, BARRIER, 0));
        assert_eq!(GetLastError(&mut ctx), 0xdeadbeef);
    }
    assert!(EnterSynchronizationBarrier(&mut ctx, BARRIER, 7)); // sync.c 3283: every valid flag
    SetLastError(&mut ctx, 0xdeadbeef);
    assert!(DeleteSynchronizationBarrier(&mut ctx, BARRIER));
    assert_eq!(GetLastError(&mut ctx), 0xdeadbeef);
}

/// sync.c test_barrier_thread with 3 threads (2 spawned + this one): each counts itself in and
/// enters; every one leaves with all 3 counted (3157), and exactly one gets TRUE (3362).
#[test]
fn barrier_round_waits_for_every_thread() {
    in_own_process(
        concat!(module_path!(), "::barrier_round_waits_for_every_thread"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for a in [COUNT, TRUE_RETS, SEEN_ALL] {
                ctx.memory.write::<u32>(a, 0);
            }
            assert!(InitializeSynchronizationBarrier(&mut ctx, BARRIER, 3, -1));
            static DONE: AtomicU32 = AtomicU32::new(0);
            let enter = |t: &mut runtime::Context| {
                InterlockedIncrement(t, COUNT);
                if EnterSynchronizationBarrier(t, BARRIER, 0) {
                    InterlockedIncrement(t, TRUE_RETS);
                }
                if t.memory.read::<u32>(COUNT) == 3 {
                    InterlockedIncrement(t, SEEN_ALL);
                }
            };
            for tid in [9, 10] {
                spawn(&mut ctx, tid, move |t| {
                    enter(t);
                    DONE.fetch_add(1, Ordering::SeqCst);
                });
            }
            // Let both block in the barrier before this thread completes the round.
            assert!(wait_for(&mut ctx, |c| c.memory.read::<u32>(COUNT) == 2));
            Sleep(&mut ctx, 50);
            assert_eq!(
                DONE.load(Ordering::SeqCst),
                0,
                "a thread left before the round was complete"
            );
            enter(&mut ctx);
            assert!(wait_for(&mut ctx, |_| DONE.load(Ordering::SeqCst) == 2));
            assert_eq!(ctx.memory.read::<u32>(SEEN_ALL), 3);
            assert_eq!(ctx.memory.read::<u32>(TRUE_RETS), 1);
            // The round is over: the next one starts from 0 (sync.c 3329 reuses it).
            assert_eq!(ctx.memory.read::<u32>(BARRIER + 8), 0);
        },
    );
}

/// sync.c 3337-3362 (flags 0): a thread waits in a 2-thread barrier, entered without NO_DELETE;
/// DeleteSynchronizationBarrier on another thread doesn't return (WAIT_TIMEOUT after 100 ms)
/// until a thread entering with NO_DELETE completes the round.
#[test]
fn barrier_delete_waits_for_threads_in_it() {
    in_own_process(
        concat!(module_path!(), "::barrier_delete_waits_for_threads_in_it"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            ctx.memory.write::<u32>(TRUE_RETS, 0);
            assert!(InitializeSynchronizationBarrier(&mut ctx, BARRIER, 2, -1));
            static ENTERED: AtomicU32 = AtomicU32::new(0);
            static LEFT: AtomicU32 = AtomicU32::new(0);
            static DELETED: AtomicU32 = AtomicU32::new(0);
            spawn(&mut ctx, 9, |t| {
                ENTERED.store(1, Ordering::SeqCst);
                if EnterSynchronizationBarrier(t, BARRIER, 0) {
                    InterlockedIncrement(t, TRUE_RETS);
                }
                LEFT.store(1, Ordering::SeqCst);
            });
            assert!(wait_for(&mut ctx, |_| ENTERED.load(Ordering::SeqCst) == 1));
            Sleep(&mut ctx, 20);
            spawn(&mut ctx, 10, |t| {
                assert!(DeleteSynchronizationBarrier(t, BARRIER));
                DELETED.store(1, Ordering::SeqCst);
            });
            Sleep(&mut ctx, 100);
            assert_eq!(
                DELETED.load(Ordering::SeqCst),
                0,
                "Delete returned with a thread in the barrier"
            );
            assert_eq!(LEFT.load(Ordering::SeqCst), 0);
            if EnterSynchronizationBarrier(&mut ctx, BARRIER, NO_DELETE) {
                InterlockedIncrement(&mut ctx, TRUE_RETS);
            }
            assert!(wait_for(&mut ctx, |_| DELETED.load(Ordering::SeqCst) == 1));
            assert_eq!(LEFT.load(Ordering::SeqCst), 1);
            assert_eq!(ctx.memory.read::<u32>(TRUE_RETS), 1);
        },
    );
}

/// SRW locks prefer a waiting exclusive acquirer (Wine's tests sync.c srwlock_base_thread2 seq
/// 24-25, which pass on Windows: "thread waiting for exclusive access to the SHMLock was not
/// preferred", 2630; its knock-on "wrong order", 2610): with a shared owner and a thread
/// queued for exclusive access, TryAcquireSRWLockShared fails and AcquireSRWLockShared waits
/// until the exclusive owner has been and gone.
#[test]
fn srw_waiting_exclusive_is_preferred() {
    in_own_process(
        concat!(module_path!(), "::srw_waiting_exclusive_is_preferred"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            const SRW: u32 = 0x3200;
            const ORDER: u32 = 0x3204;
            InitializeSRWLock(&mut ctx, SRW);
            ctx.memory.write::<u32>(ORDER, 0);
            AcquireSRWLockShared(&mut ctx, SRW);
            static QUEUED: AtomicU32 = AtomicU32::new(0);
            static OUT: AtomicU32 = AtomicU32::new(0);
            spawn(&mut ctx, 9, |t| {
                QUEUED.store(1, Ordering::SeqCst);
                AcquireSRWLockExclusive(t, SRW);
                // First after the shared owner let go: nobody else got in before.
                InterlockedCompareExchange(t, ORDER, 1, 0);
                Sleep(t, 20);
                ReleaseSRWLockExclusive(t, SRW);
                OUT.store(1, Ordering::SeqCst);
            });
            assert!(wait_for(&mut ctx, |_| QUEUED.load(Ordering::SeqCst) == 1));
            Sleep(&mut ctx, 50); // the exclusive request is queued
            assert!(
                !TryAcquireSRWLockShared(&mut ctx, SRW),
                "a shared try got in ahead of a waiting exclusive"
            );
            assert!(!TryAcquireSRWLockExclusive(&mut ctx, SRW));
            // A second shared owner on another thread waits too.
            spawn(&mut ctx, 10, |t| {
                AcquireSRWLockShared(t, SRW);
                InterlockedCompareExchange(t, ORDER, 2, 0);
                ReleaseSRWLockShared(t, SRW);
            });
            Sleep(&mut ctx, 30);
            ReleaseSRWLockShared(&mut ctx, SRW);
            assert!(wait_for(&mut ctx, |_| OUT.load(Ordering::SeqCst) == 1));
            assert_eq!(
                ctx.memory.read::<u32>(ORDER),
                1,
                "the shared waiter went first"
            );
            assert!(TryAcquireSRWLockShared(&mut ctx, SRW));
            ReleaseSRWLockShared(&mut ctx, SRW);
        },
    );
}
