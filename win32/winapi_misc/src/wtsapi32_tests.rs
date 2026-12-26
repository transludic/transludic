use super::*;

#[test]
fn wts_session_notification_register_and_unregister() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::wts_session_notification_register_and_unregister"
        ),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let invalid = HWND::from_raw(0);
            let bogus = HWND::from_raw(0x1234_5678);

            // Invalid window handles fail with ERROR_INVALID_WINDOW_HANDLE (1400).
            crate::kernel32::set_last_error(0);
            assert!(!WTSRegisterSessionNotification(&mut ctx, invalid, 0));
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_WINDOW_HANDLE);

            crate::kernel32::set_last_error(0);
            assert!(!WTSRegisterSessionNotification(&mut ctx, bogus, 0));
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_WINDOW_HANDLE);

            crate::kernel32::set_last_error(0);
            assert!(!WTSUnRegisterSessionNotification(&mut ctx, invalid));
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_WINDOW_HANDLE);

            // Create a real window to test valid registration lifecycle.
            crate::guest::write_bytes(&mut ctx.memory, 0x2_0000, b"STATIC\0");
            crate::guest::write_bytes(&mut ctx.memory, 0x2_0100, b"wts\0");
            let hwnd = crate::user32::CreateWindowExA(
                &mut ctx,
                0,
                crate::Ptr::new(0x2_0000),
                crate::Ptr::new(0x2_0100),
                0,
                0,
                0,
                <crate::user32::CW as crate::FromABIParam>::from_abi(100),
                <crate::user32::CW as crate::FromABIParam>::from_abi(100),
                HWND::from_raw(0),
                0,
                0,
                crate::Ptr::new(0),
            );
            assert_ne!(hwnd.to_raw(), 0);

            // Invalid flags fail with ERROR_INVALID_PARAMETER (87).
            crate::kernel32::set_last_error(0);
            assert!(!WTSRegisterSessionNotification(&mut ctx, hwnd, 2));
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

            // Unregistering before registering fails (the code is our choice).
            crate::kernel32::set_last_error(0);
            assert!(!WTSUnRegisterSessionNotification(&mut ctx, hwnd));
            assert_eq!(crate::kernel32::last_error(), ERROR_NOT_FOUND);

            // Microsoft, WTSRegisterSessionNotification: "For every call to this function, there
            // must be a corresponding call to WTSUnRegisterSessionNotification". (Wine run
            // smaller.c differs: its unregister is always FALSE.)
            for flags in [NOTIFY_FOR_THIS_SESSION, NOTIFY_FOR_ALL_SESSIONS] {
                assert!(WTSRegisterSessionNotification(&mut ctx, hwnd, flags));
            }
            assert!(WTSUnRegisterSessionNotification(&mut ctx, hwnd));
            assert!(WTSUnRegisterSessionNotification(&mut ctx, hwnd));
            crate::kernel32::set_last_error(0);
            assert!(!WTSUnRegisterSessionNotification(&mut ctx, hwnd));
            assert_eq!(crate::kernel32::last_error(), ERROR_NOT_FOUND);

            // Ex variants reject non-local server handles and accept 0.
            assert!(!WTSRegisterSessionNotificationEx(&mut ctx, 1, hwnd, 0));
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
            assert!(WTSRegisterSessionNotificationEx(&mut ctx, 0, hwnd, 0));
            assert!(!WTSUnRegisterSessionNotificationEx(&mut ctx, 1, hwnd));
            assert!(WTSUnRegisterSessionNotificationEx(&mut ctx, 0, hwnd));

            // A window's registrations go with it.
            assert!(WTSRegisterSessionNotification(&mut ctx, hwnd, 0));
            assert!(crate::user32::DestroyWindow(&mut ctx, hwnd));
            assert!(registrations().is_empty());
        },
    );
}
