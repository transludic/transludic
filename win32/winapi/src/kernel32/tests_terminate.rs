//! TerminateThread of another thread (Wine's thread.c test_TerminateThread, 641-647): the
//! target is signalled with the code at once, its mutexes are abandoned, a suspended one is let
//! go, and an ended thread can't be suspended. A topic module of its own, so new tests don't
//! append to the shared test files.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

// provenance: clean (expected values: Wine 12 dlls/kernel32/tests/thread.c 641-647 and
// 608-610; server/thread.c terminate_thread replaces an ended thread's exit code, suspend_thread
// of one is STATUS_ACCESS_DENIED)
/// Another thread (here a created-suspended one that never ran, id 7) terminated with 99: TRUE,
/// its handle is signalled, GetExitCodeThread gives 99, the mutex it owned is abandoned, it is
/// no longer alive, it is left to stop at its next resume point, and SuspendThread of it fails
/// with ERROR_ACCESS_DENIED. Terminating it again: TRUE, the code replaced. A handle that isn't
/// a thread: FALSE, ERROR_INVALID_HANDLE.
#[test]
fn terminate_other_thread_signals_it_at_once() {
    in_own_process(
        concat!(
            module_path!(),
            "::terminate_other_thread_signals_it_at_once"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let me = ctx.thread_id;
            let tid = 7;
            let h = {
                let mut k = lock();
                k.next_thread_id = k.next_thread_id.max(tid + 1);
                k.objects.add(Object::thread(tid, true))
            };
            super::thread::SUSPENDED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // A mutex the target owns.
            ctx.thread_id = tid;
            let m = CreateMutexA(&mut ctx, Ptr::new(0), true, Ptr::new(0));
            assert!(!m.is_null());
            ctx.thread_id = me;
            assert!(thread_alive(tid));

            assert!(TerminateThread(&mut ctx, h, 99));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0);
            let code = Ptr::<u32>::new(0x2000);
            assert!(GetExitCodeThread(&mut ctx, h, code));
            assert_eq!(ctx.memory.read::<u32>(0x2000), 99);
            assert_eq!(WaitForSingleObject(&mut ctx, m, 0), 0x80); // WAIT_ABANDONED
            assert!(!thread_alive(tid));
            assert!(super::thread::terminated_pending(tid));
            assert_eq!(
                super::thread::SUSPENDED.load(std::sync::atomic::Ordering::Relaxed),
                0
            );
            set_last_error(0xdeadbeef);
            assert_eq!(SuspendThread(&mut ctx, h), u32::MAX);
            assert_eq!(last_error(), 5); // ERROR_ACCESS_DENIED

            assert!(TerminateThread(&mut ctx, h, 100));
            assert!(GetExitCodeThread(&mut ctx, h, Ptr::new(0x2000)));
            assert_eq!(ctx.memory.read::<u32>(0x2000), 100);

            set_last_error(0xdeadbeef);
            assert!(!TerminateThread(&mut ctx, m, 1));
            assert_eq!(last_error(), 6);
            set_last_error(0xdeadbeef);
            assert!(!TerminateThread(
                &mut ctx,
                crate::HANDLE::from_raw(0x1234),
                1
            ));
            assert_eq!(last_error(), 6);
        },
    );
}
