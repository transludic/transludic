//! Issue 2978 (Tier 1B): Waitable synchronization builtins (`SetEvent`, `ResetEvent`,
//! `PulseEvent`, `ReleaseSemaphore`, `ReleaseMutex`, `WaitForSingleObject*`,
//! `WaitForMultipleObjects*`, `QueueUserAPC`) run under `#[dllexport(nolock)]` in parallel mode
//! using per-object / per-WFMO-thread `WaitNotify` wakeups without touching `WINAPI_GIL` or
//! global `SIGNALS` broadcasts, while preserving WFMO wait-any/wait-all, alertable APCs,
//! `SuspendThread`, and `TerminateThread` wakeup semantics.

use crate::HANDLE;
use crate::test_util::{
    CALLBACK_1, ON_CALLBACK, STACK, context, in_own_process_with_env, push_call,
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
                    .any(|(tid, _)| *tid == 13)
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
