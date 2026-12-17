//! GetCursorPos on a thread other than the one that pumps host input (issue 1588: the Curse of
//! Monkey Island demo reads the cursor on an input thread of its own). The cursor is the
//! desktop's, not a thread's (Wine: dlls/win32u/input.c NtUserGetCursorPos reads the shared
//! desktop cursor; SetCursorPos, NtUserSetCursorPos, updates it), so a second thread sees where
//! the first put it. Expected values: Wine's (a position set on one thread is read on another).

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

#[test]
fn cursor_pos_is_the_same_on_another_thread() {
    in_own_process(
        concat!(module_path!(), "::cursor_pos_is_the_same_on_another_thread"),
        || {
            let mut ctx = context_of(0x10000);
            // The host belongs to this thread from here on (its first use).
            assert!(SetCursorPos(&mut ctx, 123, 45));
            let pt = crate::Ptr::<crate::POINT>::new(0x1000);
            assert!(GetCursorPos(&mut ctx, pt));
            let (x, y) = std::thread::spawn(|| {
                let mut ctx = context_of(0x10000);
                let pt = || crate::Ptr::<crate::POINT>::new(0x1000);
                assert!(GetCursorPos(&mut ctx, pt()));
                let p = pt().read(&ctx.memory).expect("POINT written");
                (p.x, p.y)
            })
            .join()
            .expect("GetCursorPos panicked on the second thread");
            assert_eq!((x, y), (123, 45));
        },
    );
}
