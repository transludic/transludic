//! Issue 2978 (Tier 1B): Waitable synchronization builtins (`SetEvent`, `ResetEvent`,
//! `PulseEvent`, `ReleaseSemaphore`, `ReleaseMutex`, `WaitForSingleObject*`,
//! `WaitForMultipleObjects*`, `QueueUserAPC`) run under `#[dllexport(nolock)]` in parallel mode
//! using per-object / per-WFMO-thread `WaitNotify` wakeups without touching `WINAPI_GIL` or
//! global `SIGNALS` broadcasts, while preserving WFMO wait-any/wait-all, alertable APCs,
//! `SuspendThread`, and `TerminateThread` wakeup semantics.

use crate::HANDLE;
use crate::test_util::{
    CALLBACK_1, CALLBACK_A, ON_CALLBACK, STACK, context, in_own_process_with_env, push_call,
};
use runtime::{Context, Memory};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::time::Duration;

const WAIT_OBJECT_0: u32 = 0;
const WAIT_IO_COMPLETION: u32 = 0xc0;
const WAIT_TIMEOUT: u32 = 0x102;
const INFINITE: u32 = u32::MAX;

fn call_stdcall(
    ctx: &mut Context,
    stack: u32,
    f: fn(&mut Context) -> runtime::Cont,
    args: &[u32],
) -> u32 {
    ctx.cpu.regs.esp = stack;
    push_call(ctx, args);
    f(ctx);
    assert_eq!(ctx.cpu.regs.esp, stack);
    ctx.cpu.regs.eax
}

fn setup_mem() -> Memory<'static> {
    let mut mem = Memory::leak_new(16 << 20);
    mem.null_page = false;
    crate::kernel32::init_state(0, 0..0);
    mem
}

/// Spawn a worker running in guest parallel state (`holding_gil() == false`, `threaded() == true`)
/// without acquiring `WINAPI_GIL` on entry/exit, so tests can hold `WINAPI_GIL` continuously on
/// another thread for the full duration of the test.
fn spawn_guest_worker<F>(f: F) -> std::thread::JoinHandle<()>
where
    F: FnOnce() + Send + 'static,
{
    let ticket = crate::gil::thread_created();
    std::thread::spawn(move || {
        struct Ticket(u64);
        impl Drop for Ticket {
            fn drop(&mut self) {
                crate::gil::thread_failed(self.0);
            }
        }
        let _ticket = Ticket(ticket);
        assert!(!crate::gil::holding_gil());
        f();
    })
}

/// 2-thread and 4-thread event ping-pong via stdcall wrappers while another thread continuously
/// holds `WINAPI_GIL` under `THESEUS_STRICT_LOCKS=1`. Proves neither `SetEvent` nor
/// `WaitForSingleObject` acquires `WINAPI_GIL`.
#[test]
fn event_pingpong_2t_and_4t_while_gil_held() {
    in_own_process_with_env(
        concat!(module_path!(), "::event_pingpong_2t_and_4t_while_gil_held"),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingTest");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            // 2-thread ping-pong
            {
                let mut main_ctx = context();
                main_ctx.memory = mem.unsafe_clone();
                main_ctx.thread_id = 1;
                let ev_a = call_stdcall(
                    &mut main_ctx,
                    STACK,
                    super::CreateEventA_stdcall,
                    &[0, 0, 0, 0],
                );
                let ev_b = call_stdcall(
                    &mut main_ctx,
                    STACK,
                    super::CreateEventA_stdcall,
                    &[0, 0, 0, 0],
                );
                assert_ne!(ev_a, 0);
                assert_ne!(ev_b, 0);

                const ROUNDS: u32 = 200;
                let wmem = mem.unsafe_clone();
                let worker = spawn_guest_worker(move || {
                    let mut ctx = context();
                    ctx.memory = wmem;
                    ctx.thread_id = 2;
                    let sp = STACK + 0x1_0000;
                    for _ in 0..ROUNDS {
                        let r = call_stdcall(
                            &mut ctx,
                            sp,
                            super::WaitForSingleObject_stdcall,
                            &[ev_a, INFINITE],
                        );
                        assert_eq!(r, WAIT_OBJECT_0);
                        assert_eq!(
                            call_stdcall(&mut ctx, sp, super::SetEvent_stdcall, &[ev_b]),
                            1
                        );
                    }
                });

                for _ in 0..ROUNDS {
                    assert_eq!(
                        call_stdcall(&mut main_ctx, STACK, super::SetEvent_stdcall, &[ev_a]),
                        1
                    );
                    let r = call_stdcall(
                        &mut main_ctx,
                        STACK,
                        super::WaitForSingleObject_stdcall,
                        &[ev_b, INFINITE],
                    );
                    assert_eq!(r, WAIT_OBJECT_0);
                }
                worker.join().unwrap();
            }

            // 4-thread ring ping-pong (T0 -> T1 -> T2 -> T3 -> T0)
            {
                let mut main_ctx = context();
                main_ctx.memory = mem.unsafe_clone();
                main_ctx.thread_id = 1;
                let evs: [u32; 4] = std::array::from_fn(|_| {
                    let h = call_stdcall(
                        &mut main_ctx,
                        STACK,
                        super::CreateEventA_stdcall,
                        &[0, 0, 0, 0],
                    );
                    assert_ne!(h, 0);
                    h
                });
                const RING_ROUNDS: u32 = 80;
                let bar = Arc::new(Barrier::new(4));
                let mut handles = Vec::new();
                for i in 0..4usize {
                    let wmem = mem.unsafe_clone();
                    let bar = bar.clone();
                    let my_ev = evs[i];
                    let next_ev = evs[(i + 1) % 4];
                    handles.push(spawn_guest_worker(move || {
                        let mut ctx = context();
                        ctx.memory = wmem;
                        ctx.thread_id = 10 + i as u32;
                        let sp = STACK + ((i as u32 + 2) * 0x1_0000);
                        bar.wait();
                        for _ in 0..RING_ROUNDS {
                            if i == 0 {
                                assert_eq!(
                                    call_stdcall(&mut ctx, sp, super::SetEvent_stdcall, &[next_ev]),
                                    1
                                );
                                assert_eq!(
                                    call_stdcall(
                                        &mut ctx,
                                        sp,
                                        super::WaitForSingleObject_stdcall,
                                        &[my_ev, INFINITE]
                                    ),
                                    WAIT_OBJECT_0
                                );
                            } else {
                                assert_eq!(
                                    call_stdcall(
                                        &mut ctx,
                                        sp,
                                        super::WaitForSingleObject_stdcall,
                                        &[my_ev, INFINITE]
                                    ),
                                    WAIT_OBJECT_0
                                );
                                assert_eq!(
                                    call_stdcall(&mut ctx, sp, super::SetEvent_stdcall, &[next_ev]),
                                    1
                                );
                            }
                        }
                    }));
                }
                for h in handles {
                    h.join().unwrap();
                }
            }

            let _ = release_tx.send(());
            holder.join().unwrap();
        },
    );
}

/// WFMO non-blocking poll (`timeout == 0`), blocking wait-any (`bWaitAll = FALSE`), blocking
/// wait-all (`bWaitAll = TRUE`), `ReleaseSemaphore`, `ReleaseMutex`, `ResetEvent`, and
/// `PulseEvent` all run while another thread continuously holds `WINAPI_GIL`.
#[test]
fn wfmo_poll_wait_any_and_wait_all_while_gil_held() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::wfmo_poll_wait_any_and_wait_all_while_gil_held"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingTest");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            let mut ctx = context();
            ctx.memory = mem.unsafe_clone();
            ctx.thread_id = 1;

            // Create 2 manual-reset events, a semaphore (0/2), and an owned mutex.
            let e0 = call_stdcall(&mut ctx, STACK, super::CreateEventA_stdcall, &[0, 1, 0, 0]);
            let e1 = call_stdcall(&mut ctx, STACK, super::CreateEventA_stdcall, &[0, 1, 0, 0]);
            let sem = call_stdcall(
                &mut ctx,
                STACK,
                super::CreateSemaphoreA_stdcall,
                &[0, 0, 2, 0],
            );
            let mtx = call_stdcall(&mut ctx, STACK, super::CreateMutexA_stdcall, &[0, 1, 0]);
            assert!(e0 != 0 && e1 != 0 && sem != 0 && mtx != 0);

            // Write handle array into guest memory for WFMO.
            let arr = 0x5000u32;
            ctx.memory.write::<u32>(arr, e0);
            ctx.memory.write::<u32>(arr + 4, e1);
            ctx.memory.write::<u32>(arr + 8, sem);

            // 1) Non-blocking poll (timeout == 0): WAIT_TIMEOUT.
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    STACK,
                    super::WaitForMultipleObjects_stdcall,
                    &[3, arr, 0, 0]
                ),
                WAIT_TIMEOUT
            );

            // 2) Blocking wait-any: worker releases semaphore -> returns WAIT_OBJECT_0 + 2.
            let wmem = mem.unsafe_clone();
            let t_any = spawn_guest_worker(move || {
                std::thread::sleep(Duration::from_millis(15));
                let mut w = context();
                w.memory = wmem;
                w.thread_id = 2;
                let prev_addr = 0x6000u32;
                assert_eq!(
                    call_stdcall(
                        &mut w,
                        STACK + 0x1_0000,
                        super::ReleaseSemaphore_stdcall,
                        &[sem, 1, prev_addr]
                    ),
                    1
                );
                assert_eq!(w.memory.read::<u32>(prev_addr), 0);
            });
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    STACK,
                    super::WaitForMultipleObjects_stdcall,
                    &[3, arr, 0, INFINITE]
                ),
                WAIT_OBJECT_0 + 2
            );
            t_any.join().unwrap();

            // 3) Blocking wait-all on [e0, e1, sem]: worker signals all three staggered.
            let wmem2 = mem.unsafe_clone();
            let t_all = spawn_guest_worker(move || {
                let mut w = context();
                w.memory = wmem2;
                w.thread_id = 3;
                let sp = STACK + 0x2_0000;
                std::thread::sleep(Duration::from_millis(10));
                assert_eq!(call_stdcall(&mut w, sp, super::SetEvent_stdcall, &[e0]), 1);
                std::thread::sleep(Duration::from_millis(10));
                assert_eq!(
                    call_stdcall(&mut w, sp, super::ReleaseSemaphore_stdcall, &[sem, 1, 0]),
                    1
                );
                std::thread::sleep(Duration::from_millis(10));
                assert_eq!(call_stdcall(&mut w, sp, super::SetEvent_stdcall, &[e1]), 1);
            });
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    STACK,
                    super::WaitForMultipleObjects_stdcall,
                    &[3, arr, 1, INFINITE]
                ),
                WAIT_OBJECT_0
            );
            t_all.join().unwrap();

            // ResetEvent clears manual-reset events.
            assert_eq!(
                call_stdcall(&mut ctx, STACK, super::ResetEvent_stdcall, &[e0]),
                1
            );
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    STACK,
                    super::WaitForSingleObject_stdcall,
                    &[e0, 0]
                ),
                WAIT_TIMEOUT
            );

            // 4) Mutex handoff while GIL is held: worker waits on mtx, main releases it.
            let got_mtx = Arc::new(AtomicBool::new(false));
            let got_mtx_w = got_mtx.clone();
            let wmem3 = mem.unsafe_clone();
            let t_mtx = spawn_guest_worker(move || {
                let mut w = context();
                w.memory = wmem3;
                w.thread_id = 4;
                let sp = STACK + 0x3_0000;
                assert_eq!(
                    call_stdcall(
                        &mut w,
                        sp,
                        super::WaitForSingleObject_stdcall,
                        &[mtx, INFINITE]
                    ),
                    WAIT_OBJECT_0
                );
                got_mtx_w.store(true, Ordering::SeqCst);
                assert_eq!(
                    call_stdcall(&mut w, sp, super::ReleaseMutex_stdcall, &[mtx]),
                    1
                );
            });
            std::thread::sleep(Duration::from_millis(15));
            assert!(!got_mtx.load(Ordering::SeqCst));
            assert_eq!(
                call_stdcall(&mut ctx, STACK, super::ReleaseMutex_stdcall, &[mtx]),
                1
            );
            t_mtx.join().unwrap();
            assert!(got_mtx.load(Ordering::SeqCst));

            // 5) PulseEvent wakes a blocked waiter while GIL is held.
            let wmem4 = mem.unsafe_clone();
            let t_pulse = spawn_guest_worker(move || {
                let mut w = context();
                w.memory = wmem4;
                w.thread_id = 5;
                while !super::event::test_event_waiters(HANDLE::from_raw(e0)).contains(&1) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(
                    call_stdcall(&mut w, STACK + 0x4_0000, super::PulseEvent_stdcall, &[e0]),
                    1
                );
            });
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    STACK,
                    super::WaitForSingleObject_stdcall,
                    &[e0, INFINITE]
                ),
                WAIT_OBJECT_0
            );
            t_pulse.join().unwrap();
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    STACK,
                    super::WaitForSingleObject_stdcall,
                    &[e0, 0]
                ),
                WAIT_TIMEOUT
            );

            let _ = release_tx.send(());
            holder.join().unwrap();
        },
    );
}

/// Alertable `WaitForSingleObjectEx(..., TRUE)` wakes immediately on `QueueUserAPC` from another
/// thread, executes the APC, and returns `WAIT_IO_COMPLETION` — even while `WINAPI_GIL` is held.
#[test]
fn alertable_wait_wakes_on_queue_user_apc_while_gil_held() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::alertable_wait_wakes_on_queue_user_apc_while_gil_held"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingTest");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            let mut ctx = context();
            ctx.memory = mem.unsafe_clone();
            ctx.thread_id = 1;

            // Register thread 1's handle so QueueUserAPC can resolve it.
            let h_main = crate::kernel32::lock()
                .objects
                .add(super::Object::thread(1, false));
            let ev = call_stdcall(&mut ctx, STACK, super::CreateEventA_stdcall, &[0, 1, 0, 0]);
            assert_ne!(ev, 0);

            let ran = Arc::new(Mutex::new(Vec::new()));
            let seen = ran.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |_, addr, args| {
                    seen.lock().unwrap().push((addr, args[0]));
                }));
            });

            let h_main_raw = h_main.to_raw();
            let wmem = mem.unsafe_clone();
            let queuer = spawn_guest_worker(move || {
                std::thread::sleep(Duration::from_millis(25));
                let mut w = context();
                w.memory = wmem;
                w.thread_id = 2;
                let r = call_stdcall(
                    &mut w,
                    STACK + 0x1_0000,
                    super::QueueUserAPC_stdcall,
                    &[CALLBACK_1, h_main_raw, 0x1337],
                );
                assert_eq!(r, 1);
            });

            let r = call_stdcall(
                &mut ctx,
                STACK,
                super::WaitForSingleObjectEx_stdcall,
                &[ev, 30_000, 1],
            );
            queuer.join().unwrap();
            assert_eq!(r, WAIT_IO_COMPLETION);
            assert_eq!(*ran.lock().unwrap(), vec![(CALLBACK_1, 0x1337)]);

            let _ = release_tx.send(());
            holder.join().unwrap();
        },
    );
}

/// `SuspendThread` and `TerminateThread` semantics during parallel `WaitForSingleObject`:
/// 1. A suspended waiter on an auto-reset event is passed over by `SetEvent` in favor of a
///    running waiter; after `ResumeThread` + a second `SetEvent`, the resumed waiter wakes cleanly.
/// 2. `TerminateThread` on a thread parked in `WaitForSingleObject(..., INFINITE)` wakes it from
///    its per-object `WaitNotify` and unwinds cleanly without leaking `parked_waiters`.
#[test]
fn suspend_and_terminate_during_parallel_wait() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::suspend_and_terminate_during_parallel_wait"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            main_ctx.thread_id = 1;

            // --- Part 1: SuspendThread during WaitForSingleObject ---
            let ev = call_stdcall(
                &mut main_ctx,
                STACK,
                super::CreateEventA_stdcall,
                &[0, 0, 0, 0],
            );
            let suspend_t1 = super::SuspendCount::new(0);
            let h_t1 = crate::kernel32::lock()
                .objects
                .add(super::Object::thread_counted(11, suspend_t1.clone()));
            let suspend_t2 = super::SuspendCount::new(0);
            let _h_t2 = crate::kernel32::lock()
                .objects
                .add(super::Object::thread_counted(12, suspend_t2.clone()));

            let t1_woke = Arc::new(AtomicU32::new(0));
            let t2_woke = Arc::new(AtomicU32::new(0));

            let t1_woke_c = t1_woke.clone();
            let wmem1 = mem.unsafe_clone();
            let th1 = spawn_guest_worker(move || {
                super::bind_own_suspend(11, suspend_t1);
                let mut w = context();
                w.memory = wmem1;
                w.thread_id = 11;
                crate::crash::set_context(&w);
                assert_eq!(
                    call_stdcall(
                        &mut w,
                        STACK + 0x1_0000,
                        super::WaitForSingleObject_stdcall,
                        &[ev, INFINITE]
                    ),
                    WAIT_OBJECT_0
                );
                t1_woke_c.store(1, Ordering::SeqCst);
            });

            // Wait until T1 is registered as a waiter, then suspend T1.
            while !super::event::test_event_waiters(HANDLE::from_raw(ev)).contains(&11) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(super::SuspendThread(&mut main_ctx, h_t1), 0);

            // Spawn T2 to wait behind T1 on the same auto-reset event.
            let t2_woke_c = t2_woke.clone();
            let wmem2 = mem.unsafe_clone();
            let th2 = spawn_guest_worker(move || {
                super::bind_own_suspend(12, suspend_t2);
                let mut w = context();
                w.memory = wmem2;
                w.thread_id = 12;
                crate::crash::set_context(&w);
                assert_eq!(
                    call_stdcall(
                        &mut w,
                        STACK + 0x2_0000,
                        super::WaitForSingleObject_stdcall,
                        &[ev, INFINITE]
                    ),
                    WAIT_OBJECT_0
                );
                t2_woke_c.store(1, Ordering::SeqCst);
            });
            while !super::event::test_event_waiters(HANDLE::from_raw(ev)).contains(&12) {
                std::thread::sleep(Duration::from_millis(5));
            }

            // First SetEvent must pass over suspended T1 and wake T2.
            assert_eq!(
                call_stdcall(&mut main_ctx, STACK, super::SetEvent_stdcall, &[ev]),
                1
            );
            th2.join().unwrap();
            assert_eq!(t2_woke.load(Ordering::SeqCst), 1);
            assert_eq!(t1_woke.load(Ordering::SeqCst), 0);

            // Resume T1 and SetEvent again -> T1 wakes cleanly.
            assert_eq!(super::ResumeThread(&mut main_ctx, h_t1), 1);
            assert_eq!(
                call_stdcall(&mut main_ctx, STACK, super::SetEvent_stdcall, &[ev]),
                1
            );
            th1.join().unwrap();
            assert_eq!(t1_woke.load(Ordering::SeqCst), 1);

            // --- Part 2: TerminateThread during WaitForSingleObject ---
            let ev_term = call_stdcall(
                &mut main_ctx,
                STACK,
                super::CreateEventA_stdcall,
                &[0, 1, 0, 0],
            );
            let suspend_t3 = super::SuspendCount::new(0);
            let h_t3 = crate::kernel32::lock()
                .objects
                .add(super::Object::thread_counted(13, suspend_t3.clone()));
            let wmem3 = mem.unsafe_clone();
            let _th3 = spawn_guest_worker(move || {
                super::bind_own_suspend(13, suspend_t3);
                let mut w = context();
                w.memory = wmem3;
                w.thread_id = 13;
                crate::crash::set_context(&w);
                let _ = call_stdcall(
                    &mut w,
                    STACK + 0x3_0000,
                    super::WaitForSingleObject_stdcall,
                    &[ev_term, INFINITE],
                );
            });
            while !super::event::test_event_waiters(HANDLE::from_raw(ev_term)).contains(&13) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(super::TerminateThread(&mut main_ctx, h_t3, 0x42));
            // On native hosts `host::exit_thread()` parks the OS thread forever after
            // `stop_terminated()` consumes the termination notice, so wait until T3 has both
            // dropped its `ParallelWaitGuard` and entered `stop_terminated()`.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while super::thread::terminated_pending(13)
                || crate::kernel32::lock()
                    .parked_waiters
                    .iter()
                    .any(|(tid, _, _)| *tid == 13)
            {
                assert!(
                    std::time::Instant::now() < deadline,
                    "terminated waiter did not wake and clean up"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(super::event::test_event_waiters(HANDLE::from_raw(ev_term)).is_empty());
        },
    );
}

/// H26: if a thread woken for a single Mutex or Semaphore discovers it was terminated before
/// claiming the object, it must pass the single wake on (`wake_one_raw`) so a sibling waiter is
/// never stranded forever.
#[test]
fn h26_terminated_waiter_passes_mutex_and_semaphore_wake() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h26_terminated_waiter_passes_mutex_and_semaphore_wake"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            main_ctx.thread_id = 1;

            // Test both Mutex (0) and Semaphore (1).
            for (kind, (t_a, t_b)) in [(0u32, (201u32, 202u32)), (1u32, (203u32, 204u32))] {
                let obj = if kind == 0 {
                    // Initially owned by main thread (tid 1).
                    call_stdcall(
                        &mut main_ctx,
                        STACK,
                        super::CreateMutexA_stdcall,
                        &[0, 1, 0],
                    )
                } else {
                    // Initial count 0, max count 1.
                    call_stdcall(
                        &mut main_ctx,
                        STACK,
                        super::CreateSemaphoreA_stdcall,
                        &[0, 0, 1, 0],
                    )
                };
                assert_ne!(obj, 0);

                let (winner_tx, winner_rx) = mpsc::channel();
                for (idx, tid) in [t_a, t_b].into_iter().enumerate() {
                    let s = super::SuspendCount::new(0);
                    let _h = crate::kernel32::lock()
                        .objects
                        .add(super::Object::thread_counted(tid, s.clone()));
                    let wmem = mem.unsafe_clone();
                    let wtx = winner_tx.clone();
                    let _th = spawn_guest_worker(move || {
                        super::bind_own_suspend(tid, s);
                        let mut w = context();
                        w.memory = wmem;
                        w.thread_id = tid;
                        crate::crash::set_context(&w);
                        let r = call_stdcall(
                            &mut w,
                            STACK + ((idx as u32) + 1) * 0x1_0000,
                            super::WaitForSingleObject_stdcall,
                            &[obj, INFINITE],
                        );
                        if r == WAIT_OBJECT_0 {
                            let _ = wtx.send(tid);
                        }
                    });
                }

                // Wait until both sibling waiters are parked in `parked_waiters`.
                let wait_dl = std::time::Instant::now() + Duration::from_secs(2);
                while {
                    let k = crate::kernel32::lock();
                    let count = k
                        .parked_waiters
                        .iter()
                        .filter(|(t, _, _)| *t == t_a || *t == t_b)
                        .count();
                    count < 2
                } {
                    assert!(std::time::Instant::now() < wait_dl);
                    std::thread::sleep(Duration::from_millis(2));
                }

                // Force the first thread woken by ReleaseMutex/ReleaseSemaphore to see itself as
                // terminated immediately upon returning from `notify.wait`, without sending any
                // extra broadcast wake.
                let terminated_first = Arc::new(AtomicBool::new(false));
                let tf = terminated_first.clone();
                *super::event::TEST_AFTER_WAIT_HOOK.lock().unwrap() = Some(Box::new(move |tid| {
                    if (tid == t_a || tid == t_b) && !tf.swap(true, Ordering::SeqCst) {
                        super::thread::mark_terminated_without_wake(tid);
                    }
                }));

                if kind == 0 {
                    assert_eq!(
                        call_stdcall(&mut main_ctx, STACK, super::ReleaseMutex_stdcall, &[obj]),
                        1
                    );
                } else {
                    assert_eq!(
                        call_stdcall(
                            &mut main_ctx,
                            STACK,
                            super::ReleaseSemaphore_stdcall,
                            &[obj, 1, 0]
                        ),
                        1
                    );
                }

                let winner = winner_rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("H26: sibling waiter stranded when woken thread was terminated");
                assert!(winner == t_a || winner == t_b);
                *super::event::TEST_AFTER_WAIT_HOOK.lock().unwrap() = None;
            }
        },
    );
}

/// H36: a thread woken for a Mutex/Semaphore must attempt to claim the object BEFORE running
/// due timer callbacks so a callback cannot deadlock waiting for a sibling still asleep on the
/// same object.
#[test]
fn h36_wait_claims_mutex_before_running_due_timer_callback() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h36_wait_claims_mutex_before_running_due_timer_callback"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            main_ctx.thread_id = 1;
            let mtx = call_stdcall(
                &mut main_ctx,
                STACK,
                super::CreateMutexA_stdcall,
                &[0, 1, 0],
            );
            assert_ne!(mtx, 0);

            let acquired = Arc::new(AtomicU32::new(0));
            let callback_ran_before_both = Arc::new(AtomicBool::new(false));
            let (both_tx, both_rx) = mpsc::channel();

            let mut workers = Vec::new();
            for (idx, tid) in [211u32, 212u32].into_iter().enumerate() {
                let wmem = mem.unsafe_clone();
                let acq = acquired.clone();
                let cb_flag = callback_ran_before_both.clone();
                let btx = both_tx.clone();
                workers.push(spawn_guest_worker(move || {
                    let acq_cb = acq.clone();
                    let cb_flag_cb = cb_flag.clone();
                    ON_CALLBACK.with(|c| {
                        *c.borrow_mut() = Some(Box::new(move |_, _, _| {
                            // If this callback runs while fewer than 2 threads have acquired the
                            // mutex, it would deadlock waiting on the sibling waiter!
                            if acq_cb.load(Ordering::SeqCst) < 2 {
                                cb_flag_cb.store(true, Ordering::SeqCst);
                            }
                        }));
                    });
                    let mut w = context();
                    w.memory = wmem;
                    w.thread_id = tid;
                    let sp = STACK + ((idx as u32) + 1) * 0x1_0000;
                    let r = call_stdcall(
                        &mut w,
                        sp,
                        super::WaitForSingleObject_stdcall,
                        &[mtx, INFINITE],
                    );
                    assert_eq!(r, WAIT_OBJECT_0);
                    let n = acq.fetch_add(1, Ordering::SeqCst) + 1;
                    assert_eq!(
                        call_stdcall(&mut w, sp, super::ReleaseMutex_stdcall, &[mtx]),
                        1
                    );
                    if n == 2 {
                        let _ = btx.send(());
                    }
                    ON_CALLBACK.with(|c| *c.borrow_mut() = None);
                }));
            }

            let dl = std::time::Instant::now() + Duration::from_secs(2);
            while {
                let k = crate::kernel32::lock();
                k.parked_waiters
                    .iter()
                    .filter(|(t, _, _)| *t == 211 || *t == 212)
                    .count()
                    < 2
            } {
                assert!(std::time::Instant::now() < dl);
                std::thread::sleep(Duration::from_millis(2));
            }

            // Queue an already-due one-shot timer right before releasing the mutex.
            let _tid = crate::winmm::test_push_due_timer(CALLBACK_A);
            assert_eq!(
                call_stdcall(&mut main_ctx, STACK, super::ReleaseMutex_stdcall, &[mtx]),
                1
            );

            both_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("both waiters must claim and release mutex");
            for w in workers {
                w.join().unwrap();
            }
            assert!(
                !callback_ran_before_both.load(Ordering::SeqCst),
                "H36: timer callback ran before the woken waiter claimed the mutex"
            );
        },
    );
}

/// H27: a nested `WaitForMultipleObjects` inside a timer callback must use its own `WaitNotify`
/// so dropping it does not remove the outer WFMO's registration on shared handles.
#[test]
fn h27_nested_wfmo_preserves_outer_wait_registration() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h27_nested_wfmo_preserves_outer_wait_registration"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            main_ctx.thread_id = 1;
            let ev_a = call_stdcall(
                &mut main_ctx,
                STACK,
                super::CreateEventA_stdcall,
                &[0, 1, 0, 0],
            );
            let ev_b = call_stdcall(
                &mut main_ctx,
                STACK,
                super::CreateEventA_stdcall,
                &[0, 1, 0, 0],
            );
            let ev_c = call_stdcall(
                &mut main_ctx,
                STACK,
                super::CreateEventA_stdcall,
                &[0, 1, 0, 0],
            );
            mem.write::<u32>(0x4_0000, ev_a);
            mem.write::<u32>(0x4_0004, ev_b);
            mem.write::<u32>(0x4_0010, ev_a);
            mem.write::<u32>(0x4_0014, ev_c);

            // Keep `threaded() == true` and signal `ev_a` after the nested WFMO completes.
            let (nested_done_tx, nested_done_rx) = mpsc::channel();
            let wmem = mem.unsafe_clone();
            let signaler = spawn_guest_worker(move || {
                nested_done_rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("nested WFMO callback did not run");
                // Give outer WFMO a moment to re-enter `notify.wait`.
                std::thread::sleep(Duration::from_millis(20));
                let mut w = context();
                w.memory = wmem;
                w.thread_id = 2;
                assert_eq!(
                    call_stdcall(&mut w, STACK + 0x1_0000, super::SetEvent_stdcall, &[ev_a]),
                    1
                );
            });

            // Install a due timer whose callback runs a nested WFMO on `[ev_a, ev_c]` in guest
            // mode (`gil::as_guest` mirrors `guest_enter`/`guest_leave` releasing WINAPI_GIL).
            let _timer = crate::winmm::test_push_due_timer(CALLBACK_A);
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _, _| {
                    let saved_esp = ctx.cpu.regs.esp;
                    crate::gil::as_guest(|| {
                        let r = call_stdcall(
                            ctx,
                            STACK + 0x2_0000,
                            super::WaitForMultipleObjects_stdcall,
                            &[2, 0x4_0010, 0, 15],
                        );
                        assert_eq!(r, WAIT_TIMEOUT);
                    });
                    ctx.cpu.regs.esp = saved_esp;
                    let _ = nested_done_tx.send(());
                }));
            });

            // Run outer WFMO on main thread (which has ON_CALLBACK installed) with a generous
            // 2s bound: if H27 deregistered `ev_a`, `SetEvent(ev_a)` never wakes us and we time
            // out instead of returning `WAIT_OBJECT_0`!
            let r = call_stdcall(
                &mut main_ctx,
                STACK,
                super::WaitForMultipleObjects_stdcall,
                &[2, 0x4_0000, 0, 2000],
            );
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            signaler.join().unwrap();
            assert_eq!(
                r, WAIT_OBJECT_0,
                "H27: nested WFMO deregistered outer wait from ev_a"
            );
        },
    );
}

/// H28: `wake_thread_locked` must wake ALL parked wait entries of a thread, so `QueueUserAPC`
/// (and `TerminateThread`/`ResumeThread`) wakes an inner nested alertable wait rather than only
/// the first/outer wait entry.
#[test]
fn h28_queue_user_apc_wakes_nested_alertable_wait() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h28_queue_user_apc_wakes_nested_alertable_wait"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            main_ctx.thread_id = 1;
            let h_main = crate::kernel32::lock()
                .objects
                .add(super::Object::thread_counted(
                    1,
                    super::SuspendCount::new(0),
                ));
            let ev_outer = call_stdcall(
                &mut main_ctx,
                STACK,
                super::CreateEventA_stdcall,
                &[0, 1, 0, 0],
            );
            let ev_inner = call_stdcall(
                &mut main_ctx,
                STACK,
                super::CreateEventA_stdcall,
                &[0, 1, 0, 0],
            );

            let apc_ran = Arc::new(AtomicBool::new(false));
            let apc_ran_cb = apc_ran.clone();
            let nested_result = Arc::new(AtomicU32::new(u32::MAX));
            let nested_result_cb = nested_result.clone();
            let (in_nested_tx, in_nested_rx) = mpsc::channel();

            let wmem = mem.unsafe_clone();
            let queuer = spawn_guest_worker(move || {
                in_nested_rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("nested wait callback did not start");
                // Wait until thread 1 has BOTH outer and inner waits in `parked_waiters`.
                let dl = std::time::Instant::now() + Duration::from_secs(2);
                while crate::kernel32::lock()
                    .parked_waiters
                    .iter()
                    .filter(|(t, _, _)| *t == 1)
                    .count()
                    < 2
                {
                    assert!(std::time::Instant::now() < dl);
                    std::thread::sleep(Duration::from_millis(2));
                }
                let mut w = context();
                w.memory = wmem;
                w.thread_id = 2;
                assert_eq!(
                    call_stdcall(
                        &mut w,
                        STACK + 0x1_0000,
                        super::QueueUserAPC_stdcall,
                        &[CALLBACK_1, h_main.to_raw(), 0]
                    ),
                    1
                );
            });

            let _timer = crate::winmm::test_push_due_timer(CALLBACK_A);
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _, _| {
                    let saved_esp = ctx.cpu.regs.esp;
                    // `callback_n` temporarily takes `ON_CALLBACK` while running `CALLBACK_A`;
                    // install the nested APC callback handler before entering the inner alertable
                    // wait so `CALLBACK_1` records that the APC actually executed.
                    let apc_flag = apc_ran_cb.clone();
                    ON_CALLBACK.with(|inner| {
                        *inner.borrow_mut() = Some(Box::new(move |_, addr, _| {
                            if addr == CALLBACK_1 {
                                apc_flag.store(true, Ordering::SeqCst);
                            }
                        }));
                    });
                    let _ = in_nested_tx.send(());
                    let r = crate::gil::as_guest(|| {
                        call_stdcall(
                            ctx,
                            STACK + 0x2_0000,
                            super::WaitForSingleObjectEx_stdcall,
                            &[ev_inner, 2000, 1],
                        )
                    });
                    ON_CALLBACK.with(|inner| *inner.borrow_mut() = None);
                    nested_result_cb.store(r, Ordering::SeqCst);
                    // Release the outer wait now that the nested wait finished.
                    assert!(super::SetEvent(ctx, HANDLE::from_raw(ev_outer)));
                    ctx.cpu.regs.esp = saved_esp;
                }));
            });

            let outer_r = call_stdcall(
                &mut main_ctx,
                STACK,
                super::WaitForSingleObject_stdcall,
                &[ev_outer, 2000],
            );
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            queuer.join().unwrap();

            assert_eq!(
                nested_result.load(Ordering::SeqCst),
                WAIT_IO_COMPLETION,
                "H28: QueueUserAPC did not wake the nested alertable wait"
            );
            assert!(apc_ran.load(Ordering::SeqCst));
            assert_eq!(outer_r, WAIT_OBJECT_0);
        },
    );
}

/// H83 (rest of H31): `winmm::time::publish_locked` wakes EVERY parked wait thread that runs
/// timers (skipping waiters inside a critical section or timer callback) when the earliest timer
/// due time moves strictly earlier (or transitions from no timers to at least one), releasing
/// `winmm::STATE` before calling `kernel32::wake_timer_waiters` (clean under
/// `THESEUS_STRICT_LOCKS=1`).
#[test]
fn h83_publish_wakes_all_timer_waiters_and_skips_non_timer_waiters() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h83_publish_wakes_all_timer_waiters_and_skips_non_timer_waiters"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
            ("THESEUS_TIMER_INTERRUPTS", "0"),
        ],
        || {
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            main_ctx.thread_id = 1;

            let cs = 0x3_8000u32;
            assert!(super::InitializeCriticalSectionEx(&mut main_ctx, cs, 0, 0));

            let (wake_tx, wake_rx) = mpsc::channel::<u32>();
            *super::event::TEST_AFTER_WAIT_HOOK.lock().unwrap() = Some(Box::new(move |tid| {
                let _ = wake_tx.send(tid);
            }));

            let mut events = Vec::new();
            let mut workers = Vec::new();
            // Workers 101 and 102 run timers; worker 103 waits inside a critical section so it
            // does NOT run timers and must NOT be woken by `wake_timer_waiters`.
            for i in 0..3u32 {
                let ev = call_stdcall(
                    &mut main_ctx,
                    STACK,
                    super::CreateEventA_stdcall,
                    &[0, 1, 0, 0],
                );
                assert_ne!(ev, 0);
                events.push(ev);
                let mut m = mem.unsafe_clone();
                let tid = 101 + i;
                let hold_cs = i == 2;
                workers.push(spawn_guest_worker(move || {
                    let mut ctx = context();
                    ctx.memory = m.unsafe_clone();
                    ctx.thread_id = tid;
                    let sp = STACK + 0x1000 * (i + 1);
                    if hold_cs {
                        call_stdcall(&mut ctx, sp, super::EnterCriticalSection_stdcall, &[cs]);
                    }
                    let r = call_stdcall(
                        &mut ctx,
                        sp,
                        super::WaitForSingleObject_stdcall,
                        &[ev, INFINITE],
                    );
                    if hold_cs {
                        call_stdcall(&mut ctx, sp, super::LeaveCriticalSection_stdcall, &[cs]);
                    }
                    assert_eq!(r, WAIT_OBJECT_0);
                }));
            }

            // Wait until all 3 workers are registered in `parked_waiters`.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while super::event::PARKED_WAITERS_COUNT.load(Ordering::SeqCst) < 3 {
                assert!(
                    std::time::Instant::now() < deadline,
                    "workers did not park in time"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            // Brief settle so all 3 enter `notify.wait`.
            std::thread::sleep(Duration::from_millis(10));

            let recv_two_timer_waiters = |label: &str| {
                let mut woken = vec![
                    wake_rx
                        .recv_timeout(Duration::from_secs(2))
                        .unwrap_or_else(|_| panic!("{label}: first timer waiter did not wake")),
                    wake_rx
                        .recv_timeout(Duration::from_secs(2))
                        .unwrap_or_else(|_| panic!("{label}: second timer waiter did not wake")),
                ];
                woken.sort_unstable();
                assert_eq!(
                    woken,
                    vec![101, 102],
                    "{label}: must wake BOTH timer-running waiters and skip CS waiter 103"
                );
                assert!(
                    wake_rx.recv_timeout(Duration::from_millis(60)).is_err(),
                    "{label}: non-timer CS waiter 103 must not be woken"
                );
            };

            // 1. First timer (20s): None -> Some moves deadline earlier, must wake 101 & 102 only.
            let id1 = crate::winmm::timeSetEvent(&mut main_ctx, 20_000, 0, CALLBACK_A, 0, 0);
            assert_ne!(id1, 0);
            recv_two_timer_waiters("H83 first timer");

            // 2. Later timer (40s > 20s): earliest does NOT move earlier -> 0 wakes.
            let id2 = crate::winmm::timeSetEvent(&mut main_ctx, 40_000, 0, CALLBACK_A, 0, 0);
            assert_ne!(id2, 0);
            assert!(
                wake_rx.recv_timeout(Duration::from_millis(80)).is_err(),
                "H83: later timer must not wake any parked waiter"
            );

            // 3. Earlier timer (10s < 20s): earliest moves earlier -> must wake 101 & 102 only.
            let id3 = crate::winmm::timeSetEvent(&mut main_ctx, 10_000, 0, CALLBACK_A, 0, 0);
            assert_ne!(id3, 0);
            recv_two_timer_waiters("H83 earlier timer");

            // 4. Killing the earliest timer (10s -> 20s, moves later): 0 wakes.
            assert_eq!(crate::winmm::timeKillEvent(&mut main_ctx, id3), 0);
            assert!(
                wake_rx.recv_timeout(Duration::from_millis(80)).is_err(),
                "H83: killing earliest timer (moving deadline later) must not wake parked waiters"
            );

            // Clean up.
            assert_eq!(crate::winmm::timeKillEvent(&mut main_ctx, id1), 0);
            assert_eq!(crate::winmm::timeKillEvent(&mut main_ctx, id2), 0);
            *super::event::TEST_AFTER_WAIT_HOOK.lock().unwrap() = None;
            for ev in events {
                call_stdcall(&mut main_ctx, STACK, super::SetEvent_stdcall, &[ev]);
            }
            for w in workers {
                w.join().unwrap();
            }
        },
    );
}

/// H84: `WakeAllConditionVariable` uses atomic `fetch_add` and `cv_sleep` uses atomic `load`, so
/// concurrent wakes never lose an increment and a sleeper never misses a concurrent wake.
#[test]
fn h84_wake_all_condition_variable_atomic_fetch_add_never_loses_wake() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h84_wake_all_condition_variable_atomic_fetch_add_never_loses_wake"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_mem();
            crate::gil::first_thread();

            let mut main_ctx = context();
            main_ctx.memory = mem.unsafe_clone();
            main_ctx.thread_id = 1;

            let cv = 0x3_9000u32;
            let cs = 0x3_9100u32;
            super::InitializeConditionVariable(&mut main_ctx, cv);
            assert!(super::InitializeCriticalSectionEx(&mut main_ctx, cs, 0, 0));

            // Part 1: Two threads concurrently hammer WakeAllConditionVariable; every wake must
            // increment the condition variable word atomically with zero lost updates.
            const N: u32 = 500;
            let b = Arc::new(Barrier::new(2));
            let b2 = b.clone();
            let m2 = mem.unsafe_clone();
            let t2 = spawn_guest_worker(move || {
                let mut ctx = context();
                ctx.memory = m2;
                ctx.thread_id = 2;
                b2.wait();
                for _ in 0..N {
                    super::WakeAllConditionVariable(&mut ctx, cv);
                }
            });

            b.wait();
            for _ in 0..N {
                super::WakeAllConditionVariable(&mut main_ctx, cv);
            }
            t2.join().unwrap();
            assert_eq!(
                mem.atomic_load::<u32>(cv),
                2 * N,
                "H84: concurrent WakeAllConditionVariable lost increments"
            );

            // Part 2: Forced-order SleepConditionVariableCS + WakeAllConditionVariable.
            let b_sleep = Arc::new(Barrier::new(2));
            let b_sleep_w = b_sleep.clone();
            let m_w = mem.unsafe_clone();
            let (woke_tx, woke_rx) = mpsc::channel();
            let sleeper = spawn_guest_worker(move || {
                let mut ctx = context();
                ctx.memory = m_w;
                ctx.thread_id = 3;
                let sp = STACK + 0x2000;
                call_stdcall(&mut ctx, sp, super::EnterCriticalSection_stdcall, &[cs]);
                b_sleep_w.wait();
                let ok = super::SleepConditionVariableCS(&mut ctx, cv, cs, 5_000);
                // Reacquired CS on return.
                assert_eq!(ctx.memory.atomic_load::<u32>(cs + 12), 3);
                call_stdcall(&mut ctx, sp, super::LeaveCriticalSection_stdcall, &[cs]);
                woke_tx.send(ok).unwrap();
            });

            b_sleep.wait();
            // Acquiring `cs` guarantees `sleeper` has already captured `seen = atomic_load(cv)`
            // and released `cs` inside `cv_sleep`.
            call_stdcall(
                &mut main_ctx,
                STACK,
                super::EnterCriticalSection_stdcall,
                &[cs],
            );
            super::WakeAllConditionVariable(&mut main_ctx, cv);
            call_stdcall(
                &mut main_ctx,
                STACK,
                super::LeaveCriticalSection_stdcall,
                &[cs],
            );

            assert!(
                woke_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("H84: SleepConditionVariableCS did not wake"),
                "H84: SleepConditionVariableCS timed out instead of waking"
            );
            sleeper.join().unwrap();
        },
    );
}
