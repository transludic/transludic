//! Windows Multimedia leaf crate (`winmm`), split out of `win32/winapi` so edits to `winmm`
//! rebuild this crate instead of the core (deusex-web traces/crate-split-map.md, step X5).
//! Users depend on `win32/winapi_facade`, which re-exports `winmm` as `winapi::winmm` and
//! calls `register_hooks` at startup.
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

// Core items at `crate::*` so moved `winmm` modules keep their `crate::...` imports unchanged.
use ::winapi::*;

pub mod winmm;

/// Register `winmm` scheduling/audio/thread-teardown hooks and replay pure-builtin entry with
/// `winapi` core. Idempotent; called at startup by `winapi_facade::install_leaf_hooks` and on
/// first `winmm::state()` / test-helper access.
pub fn register_hooks() {
    ::winapi::hooks::install_winmm(
        winmm::in_timer,
        winmm::next_timer_in,
        winmm::take_timer_counts,
        winmm::run_timers,
        winmm::has_audio_timers,
        winmm::mark_audio_timer,
        winmm::run_audio_timers,
        winmm::thread_exiting,
    );
    #[cfg(target_os = "linux")]
    ::winapi::replay::register_pure_builtin(winmm::timeGetTime_stdcall);
}

#[cfg(test)]
mod nolock_timer_tests;

#[cfg(test)]
mod integration_tests {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    use runtime::Context;

    use crate::HANDLE;
    use crate::test_util::{CALLBACK_A, ON_CALLBACK, context, in_own_process};

    const PAST: u32 = 0x0010_0000;
    const TAIL: u32 = 0xffff;

    /// winmm: a bad or unaligned WAVEHDR or format pointer (ref_from_prefix unwrapped an
    /// alignment or size error) is MMSYSERR_INVALPARAM; an unaligned good header works;
    /// mmioRead into a bad buffer is -1 and reads what is left of the data otherwise.
    #[test]
    fn winmm_bad_headers_and_buffers() {
        in_own_process(
            concat!(module_path!(), "::winmm_bad_headers_and_buffers"),
            || {
                let mut ctx = context();
                use crate::winmm::{
                    mmioOpenA, mmioRead, waveOutOpen, waveOutPrepareHeader, waveOutWrite,
                };
                const MMSYSERR_INVALPARAM: u32 = 11;
                let size = 32; // sizeof(WAVEHDR)
                for pwh in [PAST, TAIL] {
                    assert_eq!(
                        waveOutPrepareHeader(&mut ctx, 1, pwh, size),
                        MMSYSERR_INVALPARAM
                    );
                    // No device open: the handle is checked before the header (Wine: waveOutWrite).
                    assert_eq!(waveOutWrite(&mut ctx, 1, pwh, size), 5);
                }
                // provenance: wine-informed dlls/winmm/waveform.c waveOutPrepareHeader
                // An unaligned header is read, not refused as a bad pointer: with no device open
                // it is MMSYSERR_INVALHANDLE, and one already prepared is accepted before the
                // handle is checked (Wine: waveform.c waveOutPrepareHeader).
                ctx.memory.write::<u32>(0x2001 + 16, 1); // dwFlags: WHDR_DONE
                assert_eq!(waveOutPrepareHeader(&mut ctx, 1, 0x2001, size), 5);
                ctx.memory.write::<u32>(0x2001 + 16, 3); // WHDR_DONE | WHDR_PREPARED
                assert_eq!(waveOutPrepareHeader(&mut ctx, 1, 0x2001, size), 0);
                assert_eq!(ctx.memory.read::<u32>(0x2001 + 16), 3);
                // waveOutOpen with a format running off the memory.
                assert_eq!(
                    waveOutOpen(&mut ctx, 0x2100, 0, TAIL, 0, 0, 0),
                    MMSYSERR_INVALPARAM
                );
                // A memory file of 8 bytes: reads past its end get what is left; a bad buffer is -1.
                ctx.memory.write::<[u8; 8]>(0x3000, *b"RIFFdata");
                let mut info = [0u32; 18];
                (info[1], info[5], info[6]) = (u32::from_le_bytes(*b"MEM "), 8, 0x3000);
                ctx.memory.write(0x2200, info);
                let h = mmioOpenA(&mut ctx, 0, 0x2200, 0);
                assert_ne!(h, 0);
                assert_eq!(mmioRead(&mut ctx, h, PAST, 4), -1);
                assert_eq!(mmioRead(&mut ctx, h, 0x3100, 100), 8);
                assert_eq!(mmioRead(&mut ctx, h, 0x3100, 100), 0);
            },
        );
    }

    /// Win32 multimedia timers (`winmm::timeSetEvent`) due during an inter-frame sleep fire on
    /// schedule rather than waiting for the frame deadline to end.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn timers_due_during_inter_frame_sleep_fire_on_schedule() {
        in_own_process(
            concat!(
                module_path!(),
                "::timers_due_during_inter_frame_sleep_fire_on_schedule"
            ),
            || {
                // SAFETY: single-threaded child process before host/env init.
                unsafe { std::env::set_var("THESEUS_MAX_FPS", "25") }; // 40 ms frame period
                let mut ctx = context();
                assert_eq!(host::refresh::frame_cap_period_ns(), 40_000_000);

                let ticks = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u64>::new()));
                let t = ticks.clone();
                ON_CALLBACK.with(|cb| {
                    *cb.borrow_mut() = Some(Box::new(move |_ctx, _addr, _args| {
                        t.borrow_mut().push(host::refresh::now_ns());
                    }));
                });

                // 8 ms periodic timer (TIME_PERIODIC = 1): should fire multiple times DURING a
                // 40 ms inter-frame sleep.
                let id = crate::winmm::timeSetEvent(&mut ctx, 8, 1, CALLBACK_A, 0, 1);
                assert_ne!(id, 0, "timeSetEvent failed");

                // Frame 0: establishes deadline anchor.
                crate::pace::before_present(&mut ctx);
                // Each further frame sleeps up to 40 ms; the 8 ms timer must fire at least 3 times
                // during such a sleep, the first time in its first half (on schedule, not after
                // the wait). A loaded host can wake the thread late and spoil single frames, so
                // one good frame is enough: with timers that only run after the wait there is
                // none.
                let mut seen = Vec::new();
                let good = (0..50).any(|_| {
                    ticks.borrow_mut().clear();
                    let start = host::refresh::now_ns();
                    crate::pace::before_present(&mut ctx);
                    let len = host::refresh::now_ns().saturating_sub(start);
                    let n = ticks.borrow().len();
                    let first = ticks.borrow().first().map(|t| t.saturating_sub(start));
                    seen.push((n, first, len));
                    n >= 3 && first.is_some_and(|f| f * 2 < len)
                });

                crate::winmm::timeKillEvent(&mut ctx, id);
                ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);

                assert!(
                    good,
                    "no frame with 3 timer ticks during its sleep; (ticks, first after ns, sleep ns): {seen:?}"
                );
            },
        );
    }

    /// This process's CPU time (user + system) in clock ticks, from /proc/self/stat.
    fn cpu_ticks() -> u64 {
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        // Fields after the command's closing parenthesis: state is field 3, utime 14, stime 15.
        let rest = &stat[stat.rfind(')').unwrap() + 2..];
        let f: Vec<&str> = rest.split_whitespace().collect();
        f[11].parse::<u64>().unwrap() + f[12].parse::<u64>().unwrap()
    }

    // provenance: clean (expected behaviour: Microsoft's Sleep docs, INFINITE "the thread never
    // wakes"; a waiting thread uses no processor time (Wine: NtDelayExecution blocks))
    /// Sleep(INFINITE) while a winmm timer is due that this thread can't run (another thread's
    /// pass holds the timers) waits instead of spinning with the turn held.
    #[test]
    fn sleep_infinite_beside_a_held_timer_pass_does_not_spin() {
        in_own_process(
            concat!(
                module_path!(),
                "::sleep_infinite_beside_a_held_timer_pass_does_not_spin"
            ),
            || {
                let _ctx = context();
                crate::winmm::hold_pass_with_a_due_timer(99, CALLBACK_A);
                std::thread::spawn(|| {
                    let mut ctx = context();
                    crate::kernel32::Sleep(&mut ctx, 0xffff_ffff);
                });
                std::thread::sleep(std::time::Duration::from_millis(100));
                let before = cpu_ticks();
                std::thread::sleep(std::time::Duration::from_millis(600));
                let used = cpu_ticks() - before;
                // A spinning loop takes ~60 ticks (100 Hz) of these 600 ms; a waiting one ~0.
                assert!(used < 20, "Sleep(INFINITE) used {used} ticks in 600 ms");
            },
        );
    }

    // provenance: clean (expected behaviour: Windows runs winmm timer callbacks on one timer
    // thread, one at a time, so a second thread can't run them while one does)
    /// run_timers says whether this thread ran the due timers: not while another thread's pass
    /// holds them (Sleep(INFINITE) then sleeps a millisecond instead of spinning), yes otherwise.
    #[test]
    fn run_timers_reports_a_held_pass() {
        in_own_process(
            concat!(module_path!(), "::run_timers_reports_a_held_pass"),
            || {
                let mut ctx = context();
                crate::winmm::hold_pass_with_a_due_timer(99, CALLBACK_A);
                assert!(!crate::winmm::run_timers(&mut ctx));
                crate::winmm::thread_exiting(99);
                // The pass free: this thread runs the due timer (CALLBACK_A).
                let ran = std::rc::Rc::new(std::cell::Cell::new(false));
                let seen = ran.clone();
                ON_CALLBACK.with(|c| {
                    *c.borrow_mut() = Some(Box::new(move |_, addr, _| {
                        seen.set(seen.get() || addr == CALLBACK_A)
                    }))
                });
                assert!(crate::winmm::run_timers(&mut ctx));
                assert!(ran.get(), "the due timer's callback ran");
            },
        );
    }

    // provenance: clean (expected behaviour: Windows runs a due timeSetEvent callback while the
    // program's thread sleeps forever)
    /// Sleep(INFINITE) runs a timer that is due when this thread can take the pass. Sleep never
    /// returns, so the callback ends the child test with the panic it expects; the parent, seeing
    /// the child pass, panics the same way (a child whose Sleep returned fails: "did not panic").
    #[test]
    #[should_panic(expected = "the due timer ran during Sleep(INFINITE)")]
    fn sleep_infinite_runs_a_due_timer() {
        let out = crate::test_util::in_own_process_output(
            concat!(module_path!(), "::sleep_infinite_runs_a_due_timer"),
            || {
                let mut ctx = context();
                crate::winmm::hold_pass_with_a_due_timer(99, CALLBACK_A);
                crate::winmm::thread_exiting(99);
                ON_CALLBACK.with(|c| {
                    *c.borrow_mut() = Some(Box::new(|_, addr, _| {
                        if addr == CALLBACK_A {
                            panic!("the due timer ran during Sleep(INFINITE)");
                        }
                    }))
                });
                crate::kernel32::Sleep(&mut ctx, 0xffff_ffff);
            },
        );
        // The parent (the child's output is empty): its child panicked as expected.
        if !out.is_empty() {
            panic!("the due timer ran during Sleep(INFINITE)");
        }
    }

    /// The CALLBACK_A timer (a winmm timeSetEvent callback, run inside a wait): it sets
    /// TIMER_ENTERED, enters the critical section at CS, leaves it and sets TIMER_DONE.
    const CS: u32 = 0x3100;
    const INFINITE: u32 = u32::MAX;
    static TIMER_ENTERED: AtomicU32 = AtomicU32::new(0);
    static TIMER_DONE: AtomicU32 = AtomicU32::new(0);

    fn install_waitreg_callback() {
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, addr, a| {
                if addr == CALLBACK_A {
                    crate::kernel32::SetEvent(ctx, HANDLE::from_raw(TIMER_ENTERED.load(SeqCst)));
                    crate::kernel32::EnterCriticalSection(ctx, CS);
                    crate::kernel32::LeaveCriticalSection(ctx, CS);
                    crate::kernel32::SetEvent(ctx, HANDLE::from_raw(TIMER_DONE.load(SeqCst)));
                    return;
                }
                let event = HANDLE::from_raw(a[0]);
                crate::kernel32::SetEvent(ctx, event);
            }))
        });
    }

    // Review round 1 of crysk32d, finding 1. Wine: dlls/ntdll/threadpool.c RtlDeregisterWaitEx
    // (without a completion event) never waits: TpSetWait(NULL), then STATUS_PENDING only while a
    // callback of the wait is pending or running, else STATUS_SUCCESS; kernel32's UnregisterWait
    // -> TRUE. Windows runs winmm timer callbacks on its own timer thread; here the wait thread
    // runs a due one inside its wait. Thread A holds a critical section that such a timer callback
    // needs and unregisters the wait: the call returns TRUE (no wait callback was granted) at
    // once. Before the fix it waited for the wait thread to leave its wait, which it never did.
    #[test]
    fn unregister_does_not_wait_for_the_wait_thread() {
        in_own_process(
            concat!(
                module_path!(),
                "::unregister_does_not_wait_for_the_wait_thread"
            ),
            || {
                let mut ctx = crate::test_util::context_with(0x800_0000);
                crate::kernel32::init_state(0x40_0000, 0..0);
                {
                    let mut m = crate::kernel32::mappings();
                    m.set_limit(0x800_0000);
                    assert!(m.reserve_at("null".into(), 0, 0x10000));
                    assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
                }
                crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
                crate::kernel32::set_waitreg_test_hook(Some(install_waitreg_callback));

                let ctx = &mut ctx;
                let event = |ctx: &mut Context, manual: bool, initial: bool| {
                    let h = crate::kernel32::CreateEventA(
                        ctx,
                        crate::Ptr::new(0),
                        manual,
                        initial,
                        crate::Ptr::new(0),
                    );
                    assert!(!h.is_null());
                    h
                };
                let entered = event(ctx, true, false);
                let done = event(ctx, true, false);
                TIMER_ENTERED.store(entered.to_raw(), SeqCst);
                TIMER_DONE.store(done.to_raw(), SeqCst);
                crate::kernel32::InitializeCriticalSection(ctx, CS);
                // In the section, this thread's own waits run no timers (sync.rs in_critical_section).
                crate::kernel32::EnterCriticalSection(ctx, CS);
                let never = event(ctx, false, false);
                let complete = event(ctx, false, false);
                let w = crate::kernel32::RegisterWaitForSingleObjectEx(
                    ctx,
                    never,
                    crate::test_util::CALLBACK_2,
                    complete.to_raw().into(),
                    u32::MAX,
                    0,
                );
                assert!(!w.is_null());
                // The timer is set while the wait thread already sleeps in its wait, made with the
                // winapi lock (gil::wait_until): setting it ends that sleep too.
                let mut waited = false;
                for _ in 0..1000 {
                    if crate::gil::has_signal_waiters() {
                        waited = true;
                        break;
                    }
                    crate::kernel32::Sleep(ctx, 10);
                }
                assert!(waited, "timed out waiting for the wait thread's wait");
                crate::kernel32::Sleep(ctx, 50);
                crate::winmm::hold_pass_with_a_due_timer(99, CALLBACK_A);
                crate::winmm::thread_exiting(99);
                // The wait thread runs the due timer, whose callback blocks on the section.
                assert_eq!(
                    crate::kernel32::WaitForSingleObject(ctx, entered, INFINITE),
                    0
                );
                crate::kernel32::set_last_error(0xdead_beef);
                assert!(crate::kernel32::UnregisterWait(ctx, w.to_raw()));
                crate::kernel32::LeaveCriticalSection(ctx, CS);
                assert_eq!(crate::kernel32::WaitForSingleObject(ctx, done, INFINITE), 0);
                // No wait callback ran (the object never signalled).
                assert_eq!(
                    crate::kernel32::WaitForSingleObject(ctx, complete, 0),
                    0x102
                );
            },
        );
    }
}
