//! Issue 2011 (threads/PARALLEL.md stage 2 / THREADING-PLAN.md Tier 0): critical sections and
//! slim reader/writer locks without the winapi lock in parallel mode. Enter/Acquire takes a free
//! lock with one atomic CAS and Leave/Release frees it atomically, escalating to `WINAPI_GIL` at
//! lock rank 0 only on contention (or `cs_semaphore_failure`). Mutual exclusion, shared-reader
//! concurrency, exclusive-waiter preference, and wake-ups all hold without holding `WINAPI_GIL`
//! on the fast path, under `THESEUS_STRICT_LOCKS=1`.

use super::*;
use crate::test_util::{STACK, context, in_own_process, push_call};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const CS: u32 = 0x3000;
const SRW: u32 = 0x3040;
const COUNTER: u32 = 0x3100;
/// CRITICAL_SECTION.RecursionCount and OwningThread (winnt.h RTL_CRITICAL_SECTION, 32-bit).
const CS_RECURSION: u32 = 8;
const CS_OWNER: u32 = 12;

#[test]
fn threads_entering_at_once_keep_mutual_exclusion() {
    in_own_process(
        "kernel32::nolock_cs_tests::threads_entering_at_once_keep_mutual_exclusion",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe {
                envvar::set_var("THESEUS_THREADS", "parallel");
                envvar::set_var("THESEUS_STRICT_LOCKS", "1");
            }
            assert!(crate::gil::parallel());
            let mut ctx = context();
            InitializeCriticalSection(&mut ctx, CS);
            ctx.memory.write::<u32>(COUNTER, 0);
            const THREADS: u32 = 4;
            const ROUNDS: u32 = 20_000;
            let (done_tx, done_rx) = mpsc::channel();
            for i in 0..THREADS {
                let mem = ctx.memory.unsafe_clone();
                let ticket = crate::gil::thread_created();
                let done = done_tx.clone();
                std::thread::spawn(move || {
                    crate::gil::thread_body(ticket, move || {
                        let mut t = context();
                        t.memory = mem;
                        t.thread_id = 0x200 + i;
                        crate::gil::as_guest(|| {
                            for r in 0..ROUNDS {
                                EnterCriticalSection(&mut t, CS);
                                // Re-entering its own section (the recursion count).
                                if r % 8 == 0 {
                                    EnterCriticalSection(&mut t, CS);
                                    LeaveCriticalSection(&mut t, CS);
                                }
                                // A non-atomic increment: lost updates if two threads held it.
                                let v = t.memory.read::<u32>(COUNTER);
                                std::hint::spin_loop();
                                t.memory.write::<u32>(COUNTER, v + 1);
                                LeaveCriticalSection(&mut t, CS);
                            }
                        });
                    });
                    let _ = done.send(());
                });
            }
            for _ in 0..THREADS {
                assert!(
                    done_rx.recv_timeout(Duration::from_secs(60)).is_ok(),
                    "a thread is still in the section after 60 s: a lost wake-up"
                );
            }
            assert_eq!(ctx.memory.read::<u32>(COUNTER), THREADS * ROUNDS);
            assert_eq!(ctx.memory.read::<u32>(CS + CS_OWNER), 0);
            assert_eq!(ctx.memory.read::<u32>(CS + CS_RECURSION), 0);
        },
    );
}

#[test]
fn a_free_section_is_entered_while_another_thread_holds_the_winapi_lock() {
    in_own_process(
        "kernel32::nolock_cs_tests::a_free_section_is_entered_while_another_thread_holds_the_winapi_lock",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe {
                envvar::set_var("THESEUS_THREADS", "parallel");
                envvar::set_var("THESEUS_STRICT_LOCKS", "1");
            }
            assert!(crate::gil::parallel());
            let (held_tx, held_rx) = mpsc::channel();
            let (go_tx, go_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingTest");
                held_tx.send(()).unwrap();
                let _ = go_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let mut ctx = context();
                ctx.thread_id = 0x300;
                InitializeCriticalSection(&mut ctx, CS);
                let calls: [fn(&mut runtime::Context) -> runtime::Cont; 4] = [
                    EnterCriticalSection_stdcall,
                    TryEnterCriticalSection_stdcall,
                    LeaveCriticalSection_stdcall,
                    LeaveCriticalSection_stdcall,
                ];
                for f in calls {
                    push_call(&mut ctx, &[CS]);
                    f(&mut ctx);
                    assert_eq!(ctx.cpu.regs.esp, STACK);
                }
                let _ = tx.send((
                    ctx.memory.read::<u32>(CS + CS_OWNER),
                    ctx.memory.read::<u32>(CS + CS_RECURSION),
                ));
            });
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(10)),
                Ok((0, 0)),
                "EnterCriticalSection waited for the winapi lock"
            );
            go_tx.send(()).unwrap();
            holder.join().unwrap();
        },
    );
}

#[test]
fn srw_lock_runs_while_another_thread_holds_the_winapi_lock() {
    in_own_process(
        "kernel32::nolock_cs_tests::srw_lock_runs_while_another_thread_holds_the_winapi_lock",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe {
                envvar::set_var("THESEUS_THREADS", "parallel");
                envvar::set_var("THESEUS_STRICT_LOCKS", "1");
            }
            assert!(crate::gil::parallel());
            let (held_tx, held_rx) = mpsc::channel();
            let (go_tx, go_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingTest");
                held_tx.send(()).unwrap();
                let _ = go_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let mut ctx = context();
                ctx.thread_id = 0x301;
                InitializeSRWLock(&mut ctx, SRW);
                let calls: [fn(&mut runtime::Context) -> runtime::Cont; 8] = [
                    AcquireSRWLockExclusive_stdcall,
                    ReleaseSRWLockExclusive_stdcall,
                    TryAcquireSRWLockExclusive_stdcall,
                    ReleaseSRWLockExclusive_stdcall,
                    AcquireSRWLockShared_stdcall,
                    TryAcquireSRWLockShared_stdcall,
                    ReleaseSRWLockShared_stdcall,
                    ReleaseSRWLockShared_stdcall,
                ];
                for f in calls {
                    push_call(&mut ctx, &[SRW]);
                    f(&mut ctx);
                    assert_eq!(ctx.cpu.regs.esp, STACK);
                }
                let _ = tx.send(ctx.memory.read::<u32>(SRW));
            });
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(10)),
                Ok(0),
                "SRWLock waited for the winapi lock"
            );
            go_tx.send(()).unwrap();
            holder.join().unwrap();
        },
    );
}

/// 4 threads alternating exclusive and shared SRWLock acquisitions in parallel mode under
/// `THESEUS_STRICT_LOCKS=1`: exclusive holders never overlap any reader or writer, shared
/// readers never observe a writer, and every waiter wakes without loss.
#[test]
fn srw_lock_mixed_exclusive_and_shared_contends_cleanly() {
    in_own_process(
        "kernel32::nolock_cs_tests::srw_lock_mixed_exclusive_and_shared_contends_cleanly",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe {
                envvar::set_var("THESEUS_THREADS", "parallel");
                envvar::set_var("THESEUS_STRICT_LOCKS", "1");
            }
            assert!(crate::gil::parallel());
            let mut ctx = context();
            InitializeSRWLock(&mut ctx, SRW);
            ctx.memory.write::<u32>(COUNTER, 0);
            const THREADS: u32 = 4;
            const ROUNDS: u32 = 10_000;
            let active_readers = Arc::new(AtomicU32::new(0));
            let active_writers = Arc::new(AtomicU32::new(0));
            let (done_tx, done_rx) = mpsc::channel();
            for i in 0..THREADS {
                let mem = ctx.memory.unsafe_clone();
                let ticket = crate::gil::thread_created();
                let done = done_tx.clone();
                let readers = active_readers.clone();
                let writers = active_writers.clone();
                std::thread::spawn(move || {
                    crate::gil::thread_body(ticket, move || {
                        let mut t = context();
                        t.memory = mem;
                        t.thread_id = 0x400 + i;
                        crate::gil::as_guest(|| {
                            for r in 0..ROUNDS {
                                if r % 4 == 0 {
                                    AcquireSRWLockExclusive(&mut t, SRW);
                                    let prev_w = writers.fetch_add(1, Ordering::SeqCst);
                                    assert_eq!(prev_w, 0, "two exclusive SRW holders");
                                    assert_eq!(
                                        readers.load(Ordering::SeqCst),
                                        0,
                                        "reader active during exclusive SRW hold"
                                    );
                                    let v = t.memory.read::<u32>(COUNTER);
                                    std::hint::spin_loop();
                                    t.memory.write::<u32>(COUNTER, v + 1);
                                    writers.fetch_sub(1, Ordering::SeqCst);
                                    ReleaseSRWLockExclusive(&mut t, SRW);
                                } else {
                                    AcquireSRWLockShared(&mut t, SRW);
                                    readers.fetch_add(1, Ordering::SeqCst);
                                    assert_eq!(
                                        writers.load(Ordering::SeqCst),
                                        0,
                                        "writer active during shared SRW hold"
                                    );
                                    let _ = t.memory.read::<u32>(COUNTER);
                                    readers.fetch_sub(1, Ordering::SeqCst);
                                    ReleaseSRWLockShared(&mut t, SRW);
                                }
                            }
                        });
                    });
                    let _ = done.send(());
                });
            }
            for _ in 0..THREADS {
                assert!(
                    done_rx.recv_timeout(Duration::from_secs(60)).is_ok(),
                    "an SRW thread is still waiting after 60 s: a lost wake-up"
                );
            }
            assert_eq!(ctx.memory.read::<u32>(COUNTER), THREADS * (ROUNDS / 4));
            assert_eq!(ctx.memory.read::<u32>(SRW), 0);
        },
    );
}
