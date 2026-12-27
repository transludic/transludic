//! Timer fixes from the retro review: issue 0939 (EVENT_SET|EVENT_PULSE fires nothing, as Wine's
//! TIME_MMSysTimeCallback switch) and 0940 (an audio timer run early doesn't move its next tick
//! a period further each time).

use super::*;
use crate::test_util::{CALLBACK_A, ON_CALLBACK, context};

fn timer(id: u32, period: u32, next: u32, event: u32, audio: bool) -> Timer {
    Timer {
        id,
        period,
        next,
        periodic: true,
        callback: CALLBACK_A,
        user_data: 0,
        audio,
        event,
    }
}

// Wine: dlls/winmm/time.c TIME_MMSysTimeCallback
#[test]
fn tick_actions_as_wine() {
    assert_eq!(tick_action(0), TickAction::Call);
    assert_eq!(tick_action(0x10), TickAction::SetEvent);
    assert_eq!(tick_action(0x20), TickAction::PulseEvent);
    assert_eq!(tick_action(0x30), TickAction::Nothing);
}

/// timeSetEvent(.., hEvent, .., TIME_PERIODIC | 0x30): a due tick calls nothing.
#[test]
fn event_set_and_pulse_call_nothing() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::event_set_and_pulse_call_nothing"),
        || {
            let mut ctx = context();
            let id = 0x7100_0001;
            state().timers.push(timer(id, 10, 0, 0x30, false));
            let fired = std::rc::Rc::new(std::cell::Cell::new(0));
            let f = fired.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |_ctx, _addr, _args| f.set(f.get() + 1)))
            });
            run(&mut ctx, |t| t.id == id, 0);
            assert_eq!(fired.get(), 0);
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            state().timers.retain(|t| t.id != id);
        },
    );
}

/// A 50 ms audio timer run by the mixer every 10 ms, before it is due: its next tick stays a
/// period from the last run, not 50 ms further per run.
#[test]
fn early_audio_runs_dont_push_the_next_tick_ahead() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::early_audio_runs_dont_push_the_next_tick_ahead"
        ),
        || {
            let mut ctx = context();
            let id = 0x7100_0002;
            state().timers.push(timer(id, 50, 50, 0x30, true));
            for now in (0..100).step_by(10) {
                run(&mut ctx, |t| t.id == id && t.audio, now);
            }
            let next = state()
                .timers
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.next)
                .unwrap_or(0);
            assert!(next <= 90 + 50, "next tick at {next}");
            state().timers.retain(|t| t.id != id);
        },
    );
}

/// H22 + H12: a one-shot timer callback that unwinds (`CallbackJump` / longjmp / exception) or
/// sets `ctx.redirect != 0` must still clear `CURRENT`, restore thread priority, release
/// `RUNNING`, and remove the one-shot timer slot so subsequent timers keep firing.
#[test]
fn h22_h12_oneshot_timer_callback_unwind_and_redirect_cleanup() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::h22_h12_oneshot_timer_callback_unwind_and_redirect_cleanup"
        ),
        || {
            let mut ctx = context();
            let me = crate::HANDLE::from_raw(0xffff_fffe);

            // Subcase A: unwinding panic (e.g. TCIR CallbackJump longjmp out of timer callback).
            assert!(crate::kernel32::SetThreadPriority(&mut ctx, me, 1));
            let id_unwind = 0x7200_0001;
            state().timers.push(Timer {
                id: id_unwind,
                period: 10,
                next: 0,
                periodic: false,
                callback: CALLBACK_A,
                user_data: 0,
                audio: false,
                event: 0,
            });
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, _addr, _args| {
                    assert!(in_timer(), "CURRENT must be set inside callback");
                    assert_eq!(
                        crate::kernel32::GetThreadPriority(ctx, me),
                        THREAD_PRIORITY_TIME_CRITICAL
                    );
                    ctx.cpu.regs.eax = 0x1111_2222;
                    std::panic::panic_any("simulated CallbackJump");
                }));
            });
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run(&mut ctx, |t| t.id == id_unwind, 0);
            }));
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);

            assert!(res.is_err(), "expected simulated CallbackJump unwind");
            assert!(!in_timer(), "H22: CURRENT leaked after callback unwind");
            assert_eq!(
                RUNNING.load(Ordering::Acquire),
                0,
                "H22: RUNNING leaked after callback unwind"
            );
            assert_eq!(
                crate::kernel32::GetThreadPriority(&mut ctx, me),
                1,
                "H22: thread priority not restored after callback unwind"
            );
            assert_eq!(
                ctx.cpu.regs.eax, 0x1111_2222,
                "H22: longjmp/unwind register state must not be overwritten"
            );
            assert!(
                !state().timers.iter().any(|t| t.id == id_unwind),
                "H22: one-shot timer slot leaked after callback unwind"
            );

            // A subsequent timer must fire normally after the unwound one-shot callback.
            let id_after_unwind = 0x7200_0002;
            state().timers.push(Timer {
                id: id_after_unwind,
                period: 10,
                next: 0,
                periodic: false,
                callback: CALLBACK_A,
                user_data: 0,
                audio: false,
                event: 0,
            });
            let fired = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let f = fired.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |_, _, args| f.set(args[0])));
            });
            assert!(run(&mut ctx, |t| t.id == id_after_unwind, 0));
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            assert_eq!(fired.get(), id_after_unwind);

            // Subcase B: non-unwinding redirect (`ctx.redirect != 0`, e.g. interpreter longjmp).
            assert!(crate::kernel32::SetThreadPriority(&mut ctx, me, 2));
            let id_redirect = 0x7200_0003;
            state().timers.push(Timer {
                id: id_redirect,
                period: 10,
                next: 0,
                periodic: false,
                callback: CALLBACK_A,
                user_data: 0,
                audio: false,
                event: 0,
            });
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, _addr, _args| {
                    assert!(in_timer());
                    assert_eq!(
                        crate::kernel32::GetThreadPriority(ctx, me),
                        THREAD_PRIORITY_TIME_CRITICAL
                    );
                    ctx.redirect = 0xDEAD_BEEF;
                    ctx.cpu.regs.eax = 0x3333_4444;
                }));
            });
            assert!(run(&mut ctx, |t| t.id == id_redirect, 0));
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);

            assert!(!in_timer(), "H12: CURRENT leaked after callback redirect");
            assert_eq!(RUNNING.load(Ordering::Acquire), 0);
            assert_eq!(
                crate::kernel32::GetThreadPriority(&mut ctx, me),
                2,
                "H12: thread priority not restored after callback redirect"
            );
            assert_eq!(ctx.redirect, 0xDEAD_BEEF);
            assert_eq!(ctx.cpu.regs.eax, 0x3333_4444);
            assert!(
                !state().timers.iter().any(|t| t.id == id_redirect),
                "H12: one-shot timer slot leaked after callback redirect"
            );

            // Another timer fires normally once redirect is cleared.
            ctx.redirect = 0;
            let id_after_redirect = 0x7200_0004;
            state().timers.push(Timer {
                id: id_after_redirect,
                period: 10,
                next: 0,
                periodic: false,
                callback: CALLBACK_A,
                user_data: 0,
                audio: false,
                event: 0,
            });
            fired.set(0);
            let f2 = fired.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |_, _, args| f2.set(args[0])));
            });
            assert!(run(&mut ctx, |t| t.id == id_after_redirect, 0));
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            assert_eq!(fired.get(), id_after_redirect);
        },
    );
}
