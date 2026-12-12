//! Issue 1366: a timeSetEvent callback runs at THREAD_PRIORITY_TIME_CRITICAL, and the thread
//! that ran it gets its own priority back. Expected value from Windows, ported from Wine's
//! dlls/winmm/tests/timer.c test_priority (189).

use super::*;
use crate::test_util::{CALLBACK_A, ON_CALLBACK, context};

#[test]
fn callback_runs_time_critical() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::callback_runs_time_critical"),
        || {
            let mut ctx = context();
            let me = crate::HANDLE::from_raw(0xffff_fffe);
            let id = 0x7200_0001;
            state().timers.push(Timer {
                id,
                period: 10,
                next: 0,
                periodic: false,
                callback: CALLBACK_A,
                user_data: 0,
                audio: false,
                event: 0,
            });
            let seen = std::rc::Rc::new(std::cell::Cell::new(None));
            let s = seen.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx, _addr, _args| {
                    s.set(Some(crate::kernel32::GetThreadPriority(ctx, me)));
                }))
            });
            run(&mut ctx, |t| t.id == id, 0);
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);
            assert_eq!(
                seen.get(),
                Some(THREAD_PRIORITY_TIME_CRITICAL),
                "timer.c:189"
            );
            assert_eq!(
                crate::kernel32::GetThreadPriority(&mut ctx, me),
                0,
                "restored"
            );
        },
    );
}
