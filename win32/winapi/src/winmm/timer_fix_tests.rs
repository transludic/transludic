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
