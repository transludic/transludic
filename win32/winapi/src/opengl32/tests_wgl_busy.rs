//! Tests for cross-thread ERROR_BUSY on wglMakeCurrent / wglDeleteContext (A4-19; Wine opengl.c:3201-3204).

use super::*;

#[test]
fn cross_thread_make_current_and_delete_return_error_busy() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::cross_thread_make_current_and_delete_return_error_busy"
        ),
        || {
            crate::kernel32::init_state(0, 0..0);
            let mut ctx1 = crate::test_util::context_with(0x40000);
            ctx1.thread_id = 1;
            let mut ctx2 = crate::test_util::context_with(0x40000);
            ctx2.thread_id = 2;

            let h = contexts::create();
            assert_ne!(h, 0);
            assert!(contexts::make_current_on(h, ctx1.thread_id));
            assert!(contexts::exists_global(h));

            // Thread 2 attempting wglMakeCurrent or wglDeleteContext on thread 1's current context
            // must fail with ERROR_BUSY (170).
            const ERROR_BUSY: u32 = 170;
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!wglMakeCurrent(&mut ctx2, 0x1234, h));
            assert_eq!(crate::kernel32::GetLastError(&mut ctx2), ERROR_BUSY);

            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!wglDeleteContext(&mut ctx2, h));
            assert_eq!(crate::kernel32::GetLastError(&mut ctx2), ERROR_BUSY);

            // Releasing on thread 1 clears ownership so owner_conflict is false.
            assert!(contexts::release());
            assert!(!contexts::owner_conflict(h, ctx2.thread_id));
            assert!(contexts::delete(h));
            assert!(!contexts::exists_global(h));
        },
    );
}

/// TerminateThread of a thread with a current context (`release_owner`): no guest thread owns the
/// context any more, but its state is still loaded in the host thread. Making it current is refused
/// until that thread stops (`thread_exiting`); a context deleted meanwhile stays deleted.
#[test]
fn terminated_threads_context_is_busy_until_the_thread_stops() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::terminated_threads_context_is_busy_until_the_thread_stops"
        ),
        || {
            const MAIN: u32 = 1;
            for delete in [false, true] {
                let h = contexts::create();
                let (held_tx, held) = std::sync::mpsc::channel();
                let (stop, stop_rx) = std::sync::mpsc::channel::<()>();
                let worker = std::thread::spawn(move || {
                    assert!(contexts::make_current_on(h, 2));
                    held_tx.send(()).unwrap();
                    stop_rx.recv().unwrap();
                    contexts::thread_exiting(2);
                });
                held.recv().unwrap();
                assert!(contexts::owner_conflict(h, MAIN));

                contexts::release_owner(2);
                assert!(!contexts::owner_conflict(h, MAIN));
                assert!(!contexts::make_current_on(h, MAIN), "its state is taken");
                assert_eq!(contexts::current(), 0);
                if delete {
                    assert!(contexts::delete(h));
                }

                stop.send(()).unwrap();
                worker.join().unwrap();
                assert_eq!(contexts::is_context(h), !delete);
                assert_eq!(contexts::make_current_on(h, MAIN), !delete);
                if !delete {
                    assert!(contexts::release());
                    assert!(contexts::delete(h));
                }
            }
        },
    );
}
