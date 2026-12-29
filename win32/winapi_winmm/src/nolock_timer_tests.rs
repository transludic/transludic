//! Parallel wait + winmm timer interaction tests (moved from kernel32/nolock_sync_tests.rs
//! when winmm split into win32/winapi_winmm).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use runtime::{Context, Memory};

use crate::HANDLE;
use crate::test_util::{
    CALLBACK_1, CALLBACK_A, ON_CALLBACK, STACK, context, in_own_process_with_env, push_call,
};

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
                crate::kernel32::CreateMutexA_stdcall,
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
                        crate::kernel32::WaitForSingleObject_stdcall,
                        &[mtx, INFINITE],
                    );
                    assert_eq!(r, WAIT_OBJECT_0);
                    let n = acq.fetch_add(1, Ordering::SeqCst) + 1;
                    assert_eq!(
                        call_stdcall(&mut w, sp, crate::kernel32::ReleaseMutex_stdcall, &[mtx]),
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
                call_stdcall(
                    &mut main_ctx,
                    STACK,
                    crate::kernel32::ReleaseMutex_stdcall,
                    &[mtx]
                ),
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
                crate::kernel32::CreateEventA_stdcall,
                &[0, 1, 0, 0],
            );
            let ev_b = call_stdcall(
                &mut main_ctx,
                STACK,
                crate::kernel32::CreateEventA_stdcall,
                &[0, 1, 0, 0],
            );
            let ev_c = call_stdcall(
                &mut main_ctx,
                STACK,
                crate::kernel32::CreateEventA_stdcall,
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
                    call_stdcall(
                        &mut w,
                        STACK + 0x1_0000,
                        crate::kernel32::SetEvent_stdcall,
                        &[ev_a]
                    ),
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
                            crate::kernel32::WaitForMultipleObjects_stdcall,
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
                crate::kernel32::WaitForMultipleObjects_stdcall,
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
            let h_main =
                crate::kernel32::lock()
                    .objects
                    .add(crate::kernel32::Object::thread_counted(
                        1,
                        crate::kernel32::SuspendCount::new(0),
                    ));
            let ev_outer = call_stdcall(
                &mut main_ctx,
                STACK,
                crate::kernel32::CreateEventA_stdcall,
                &[0, 1, 0, 0],
            );
            let ev_inner = call_stdcall(
                &mut main_ctx,
                STACK,
                crate::kernel32::CreateEventA_stdcall,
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
                        crate::kernel32::QueueUserAPC_stdcall,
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
                            crate::kernel32::WaitForSingleObjectEx_stdcall,
                            &[ev_inner, 2000, 1],
                        )
                    });
                    ON_CALLBACK.with(|inner| *inner.borrow_mut() = None);
                    nested_result_cb.store(r, Ordering::SeqCst);
                    // Release the outer wait now that the nested wait finished.
                    assert!(crate::kernel32::SetEvent(ctx, HANDLE::from_raw(ev_outer)));
                    ctx.cpu.regs.esp = saved_esp;
                }));
            });

            let outer_r = call_stdcall(
                &mut main_ctx,
                STACK,
                crate::kernel32::WaitForSingleObject_stdcall,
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
            assert!(crate::kernel32::InitializeCriticalSectionEx(
                &mut main_ctx,
                cs,
                0,
                0
            ));

            let (wake_tx, wake_rx) = mpsc::channel::<u32>();
            crate::kernel32::set_after_wait_hook(Some(Box::new(move |tid| {
                let _ = wake_tx.send(tid);
            })));

            let mut events = Vec::new();
            let mut workers = Vec::new();
            // Workers 101 and 102 run timers; worker 103 waits inside a critical section so it
            // does NOT run timers and must NOT be woken by `wake_timer_waiters`.
            for i in 0..3u32 {
                let ev = call_stdcall(
                    &mut main_ctx,
                    STACK,
                    crate::kernel32::CreateEventA_stdcall,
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
                        call_stdcall(
                            &mut ctx,
                            sp,
                            crate::kernel32::EnterCriticalSection_stdcall,
                            &[cs],
                        );
                    }
                    let r = call_stdcall(
                        &mut ctx,
                        sp,
                        crate::kernel32::WaitForSingleObject_stdcall,
                        &[ev, INFINITE],
                    );
                    if hold_cs {
                        call_stdcall(
                            &mut ctx,
                            sp,
                            crate::kernel32::LeaveCriticalSection_stdcall,
                            &[cs],
                        );
                    }
                    assert_eq!(r, WAIT_OBJECT_0);
                }));
            }

            // Wait until all 3 workers are registered in `parked_waiters`.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while crate::kernel32::parked_waiters_count() < 3 {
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
            crate::kernel32::set_after_wait_hook(None);
            for ev in events {
                call_stdcall(
                    &mut main_ctx,
                    STACK,
                    crate::kernel32::SetEvent_stdcall,
                    &[ev],
                );
            }
            for w in workers {
                w.join().unwrap();
            }
        },
    );
}
