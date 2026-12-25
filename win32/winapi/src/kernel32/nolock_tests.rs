//! Issue 2011 (threads/PARALLEL.md stage 2 / THREADING-PLAN.md Tier 0): kernel32's lock-free
//! builtins. With guest threads in parallel, the builtins that touch only the caller's own TEB
//! and thread state, guest memory through atomics, FLS (its own Mutex), host clocks or constants
//! run while another thread holds the winapi lock, as Windows' and Wine's take no lock for them
//! (Wine: kernel32/thread.c KERNEL32_GetCurrentThreadId, kernelbase/thread.c TlsGetValue,
//! ntdll/error.c RtlGetLastWin32Error, kernel32/sync.c InterlockedIncrement, ntdll/time.c
//! RtlQueryPerformanceCounter). Each still gives its result, `TlsGetValue`/`TlsSetValue` never
//! alias `TlsFree` through `&TEB`/`&mut TEB`, and `GetTickCount`/`QueryPerformanceCounter`
//! escalate cleanly to `WINAPI_GIL` on the rare `ddraw::flush_held_presents` slow path.

use crate::test_util::{STACK, context, in_own_process, push_call};
use runtime::{Context, Memory};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

/// The test's TEB (fs_base), clear of the stack below STACK.
const TEB: u32 = 0x1000;
/// A guest word for the Interlocked calls.
const WORD: u32 = 0x3000;
/// Scratch output buffer for clock / SLIST calls (8-byte aligned).
const BUF: u32 = 0x3100;
/// Scratch SLIST entry (8-byte aligned).
const ENTRY: u32 = 0x3120;

/// Run `f`'s builtin with `args` on a thread of its own (its guest word at WORD starting at
/// `word`): its eax and the word after, or None if it hasn't returned within 10 s.
fn call(
    f: fn(&mut Context) -> runtime::Cont,
    args: &'static [u32],
    word: u32,
) -> Option<(u32, u32)> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut ctx = context();
        ctx.cpu.regs.fs_base = TEB;
        ctx.memory.write::<u32>(WORD, word);
        ctx.memory.write::<u64>(BUF, 0);
        ctx.memory.write::<u64>(BUF + 8, 0);
        ctx.memory.write::<u64>(ENTRY, 0);
        push_call(&mut ctx, args);
        f(&mut ctx);
        assert_eq!(ctx.cpu.regs.esp, STACK);
        let _ = tx.send((ctx.cpu.regs.eax, ctx.memory.read::<u32>(WORD)));
    });
    rx.recv_timeout(Duration::from_secs(10)).ok()
}

#[test]
fn lock_free_builtins_run_while_another_thread_holds_the_lock() {
    in_own_process(
        "kernel32::nolock_tests::lock_free_builtins_run_while_another_thread_holds_the_lock",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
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

            use super::*;
            assert_eq!(
                call(InterlockedIncrement_stdcall, &[WORD], 41),
                Some((42, 42))
            );
            assert_eq!(
                call(InterlockedDecrement_stdcall, &[WORD], 43),
                Some((42, 42))
            );
            assert_eq!(
                call(InterlockedExchange_stdcall, &[WORD, 7], 42),
                Some((42, 7))
            );
            assert_eq!(
                call(InterlockedExchangeAdd_stdcall, &[WORD, 5], 37),
                Some((37, 42))
            );
            // (Destination, Exchange, Comperand): equal, so stored.
            assert_eq!(
                call(InterlockedCompareExchange_stdcall, &[WORD, 9, 42], 42),
                Some((42, 9))
            );
            assert_eq!(
                call(InterlockedPushEntrySList_stdcall, &[BUF, ENTRY], 0).map(|r| r.0),
                Some(0)
            );
            assert_eq!(
                call(GetCurrentThread_stdcall, &[], 0).map(|r| r.0),
                Some(!1)
            );
            assert_eq!(
                call(GetCurrentProcess_stdcall, &[], 0).map(|r| r.0),
                Some(!0)
            );
            assert!(call(GetCurrentProcessId_stdcall, &[], 0).is_some());
            assert!(call(GetCurrentThreadId_stdcall, &[], 0).is_some());
            assert!(call(SetLastError_stdcall, &[5], 0).is_some());
            assert!(call(GetLastError_stdcall, &[], 0).is_some());
            assert_eq!(
                call(TlsSetValue_stdcall, &[3, 0x1234], 0).map(|r| r.0),
                Some(1)
            );
            assert!(call(TlsGetValue_stdcall, &[3], 0).is_some());
            assert_eq!(
                call(FlsSetValue_stdcall, &[1, 0x5678], 0).map(|r| r.0),
                Some(1)
            );
            assert!(call(FlsGetValue_stdcall, &[1], 0).is_some());
            assert_eq!(
                call(QueryPerformanceFrequency_stdcall, &[BUF], 0).map(|r| r.0),
                Some(1)
            );
            assert_eq!(
                call(QueryPerformanceCounter_stdcall, &[BUF], 0).map(|r| r.0),
                Some(1)
            );
            assert!(call(GetTickCount_stdcall, &[], 0).is_some());
            assert!(call(GetTickCount64_stdcall, &[], 0).is_some());
            assert!(call(GetSystemTimeAsFileTime_stdcall, &[BUF], 0).is_some());
            assert!(call(GetSystemTime_stdcall, &[BUF], 0).is_some());
            assert!(call(GetLocalTime_stdcall, &[BUF], 0).is_some());

            go_tx.send(()).unwrap();
            holder.join().unwrap();
        },
    );
}

/// Concurrent `TlsGetValue` / `TlsSetValue` (nolock) racing `TlsAlloc` / `TlsFree` (which clears
/// every registered TEB's slot): atomic guest slot accesses avoid `&TEB` / `&mut TEB` aliasing UB
/// and keep every thread's slot either the written value or 0 (cleared by `TlsFree`).
#[test]
fn tls_get_set_free_concurrent_without_teb_aliasing() {
    in_own_process(
        "kernel32::nolock_tests::tls_get_set_free_concurrent_without_teb_aliasing",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe {
                envvar::set_var("THESEUS_THREADS", "parallel");
                envvar::set_var("THESEUS_STRICT_LOCKS", "1");
            }
            assert!(crate::gil::parallel());
            crate::gil::install();
            crate::kernel32::init_state(0, 0..0);

            let mut mem = Memory::leak_new(0x10_0000);
            let mut alloc_ctx = context();
            alloc_ctx.memory = mem.unsafe_clone();
            alloc_ctx.thread_id = 1;
            const WORKERS: usize = 3;
            const TEB_BASE: u32 = 0x2_0000;
            const TEB_STRIDE: u32 = 0x1000;
            const STACK_BASE: u32 = 0x4_0000;
            const STACK_STRIDE: u32 = 0x4000;

            let mut state = super::lock();
            for i in 0..WORKERS {
                state.tebs.push(TEB_BASE + (i as u32) * TEB_STRIDE);
            }
            drop(state);

            let slot = super::TlsAlloc(&mut alloc_ctx);
            assert!(slot < 64);

            let done = Arc::new(AtomicBool::new(false));
            let ready = Arc::new(Barrier::new(WORKERS + 1));
            let mut handles = Vec::new();

            for i in 0..WORKERS {
                let done = done.clone();
                let ready = ready.clone();
                let m = mem.unsafe_clone();
                let ticket = crate::gil::thread_created();
                handles.push(std::thread::spawn(move || {
                    crate::gil::thread_body(ticket, || {
                        crate::gil::as_guest(|| {
                            let mut ctx = context();
                            ctx.memory = m;
                            ctx.thread_id = (i + 2) as u32;
                            let stack = STACK_BASE + ((i + 1) as u32) * STACK_STRIDE;
                            ctx.cpu.regs.fs_base = TEB_BASE + (i as u32) * TEB_STRIDE;
                            ready.wait();
                            let marker = 0xa000_0000u32 | ((i as u32) << 16);
                            let mut n = 0u32;
                            while !done.load(Ordering::Relaxed) {
                                let val = marker | (n & 0xffff);
                                ctx.cpu.regs.esp = stack;
                                push_call(&mut ctx, &[slot, val]);
                                super::TlsSetValue_stdcall(&mut ctx);
                                assert_eq!(ctx.cpu.regs.eax, 1);

                                ctx.cpu.regs.esp = stack;
                                push_call(&mut ctx, &[slot]);
                                super::TlsGetValue_stdcall(&mut ctx);
                                let got = ctx.cpu.regs.eax;
                                assert!(
                                    got == val || got == 0,
                                    "worker {i}: unexpected TLS value {got:#x} (expected {val:#x} or 0)"
                                );
                                n = n.wrapping_add(1);
                            }
                        });
                    });
                }));
            }

            // Main thread acts as guest calling TlsFree / TlsAlloc repeatedly.
            crate::gil::as_guest(|| {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                let main_stack = STACK_BASE;
                ctx.cpu.regs.fs_base = TEB_BASE + (WORKERS as u32) * TEB_STRIDE;
                ready.wait();
                for _ in 0..500 {
                    ctx.cpu.regs.esp = main_stack;
                    push_call(&mut ctx, &[slot]);
                    super::TlsFree_stdcall(&mut ctx);
                    assert_eq!(ctx.cpu.regs.eax, 1);

                    ctx.cpu.regs.esp = main_stack;
                    push_call(&mut ctx, &[]);
                    super::TlsAlloc_stdcall(&mut ctx);
                    assert_eq!(ctx.cpu.regs.eax, slot);
                }
                done.store(true, Ordering::Relaxed);
                // Join while outside WINAPI_GIL so workers can exit `as_guest` cleanly.
                for h in handles {
                    h.join().unwrap();
                }
            });

            // Final TlsFree clears every worker's TEB slot cleanly.
            let mut ctx = context();
            ctx.memory = mem.unsafe_clone();
            ctx.thread_id = 1;
            assert!(super::TlsFree(&mut ctx, slot));
            for i in 0..WORKERS {
                ctx.cpu.regs.fs_base = TEB_BASE + (i as u32) * TEB_STRIDE;
                assert_eq!(super::TlsGetValue(&mut ctx, slot), 0);
            }
        },
    );
}

/// `QueryPerformanceCounter` and `GetTickCount` are `dllexport(nolock)`, but when a DirectDraw
/// primary has a due held present (`ddraw::flush_held_presents`), they must escalate cleanly to
/// `WINAPI_GIL` before touching `ddraw::state()` — without tripping `THESEUS_STRICT_LOCKS=1`.
#[test]
fn clock_builtins_flush_ddraw_held_present_under_gil() {
    in_own_process(
        "kernel32::nolock_tests::clock_builtins_flush_ddraw_held_present_under_gil",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe {
                envvar::set_var("THESEUS_THREADS", "parallel");
                envvar::set_var("THESEUS_STRICT_LOCKS", "1");
            }
            assert!(crate::gil::parallel());
            crate::gil::install();
            crate::kernel32::init_state(0, 0..0);

            // Run both QueryPerformanceCounter and GetTickCount with a held present due while
            // another thread briefly holds WINAPI_GIL.
            crate::gil::as_guest(|| {
                for &(name, func, args) in &[
                    (
                        "QueryPerformanceCounter",
                        super::QueryPerformanceCounter_stdcall as fn(&mut Context) -> runtime::Cont,
                        &[BUF][..],
                    ),
                    ("GetTickCount", super::GetTickCount_stdcall, &[][..]),
                ] {
                    // Let the worker finish thread_body's initial GIL acquire and enter guest
                    // mode before the main thread grabs WINAPI_GIL.
                    let (ready_tx, ready_rx) = mpsc::channel();
                    let (go_tx, go_rx) = mpsc::channel();
                    let (done_tx, done_rx) = mpsc::channel();
                    let ticket = crate::gil::thread_created();
                    let h = std::thread::spawn(move || {
                        crate::gil::thread_body(ticket, || {
                            crate::gil::as_guest(|| {
                                let mut ctx = context();
                                ctx.cpu.regs.fs_base = TEB;
                                ctx.memory.write::<u64>(BUF, 0);
                                ready_tx.send(()).unwrap();
                                go_rx.recv().unwrap();
                                push_call(&mut ctx, args);
                                func(&mut ctx);
                                assert_eq!(ctx.cpu.regs.esp, STACK);
                                done_tx.send(ctx.cpu.regs.eax).unwrap();
                            });
                        });
                    });

                    ready_rx.recv().unwrap();
                    let lock = crate::gil::enter("HoldingTest");
                    crate::ddraw::set_held_for_test();
                    assert!(crate::ddraw::is_held_for_test());
                    go_tx.send(()).unwrap();

                    // While we hold WINAPI_GIL, the slow-path ddraw flush must wait for the lock
                    // rather than racing into ddraw::state() without owns_turn().
                    assert!(
                        done_rx.recv_timeout(Duration::from_millis(150)).is_err(),
                        "{name}: touched ddraw flush without waiting for WINAPI_GIL"
                    );
                    // Release WINAPI_GIL so the guest thread acquires it, flushes HELD cleanly
                    // under THESEUS_STRICT_LOCKS=1, and returns.
                    drop(lock);
                    let eax = done_rx
                        .recv_timeout(Duration::from_secs(10))
                        .expect("clock builtin did not finish after GIL release");
                    h.join().unwrap();
                    if name == "QueryPerformanceCounter" {
                        assert_eq!(eax, 1);
                    }
                    assert!(
                        !crate::ddraw::is_held_for_test(),
                        "{name}: held present was not cleared"
                    );
                }
            });
        },
    );
}
