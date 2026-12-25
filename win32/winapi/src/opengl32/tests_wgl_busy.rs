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
