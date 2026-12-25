use crate::Ptr;
use crate::test_util::in_own_process;
use crate::user32::{
    CloseWindow, CreateWindowExA, DestroyWindow, HWND, IsIconic, OpenIcon, ShowWindow,
};

fn create_win(ctx: &mut runtime::Context, style: u32, parent: HWND) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, 0x1_8000, b"static\0");
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(0x1_8000),
        Ptr::new(0),
        style,
        10,
        10,
        crate::FromABIParam::from_abi(120),
        crate::FromABIParam::from_abi(90),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

#[test]
fn close_window_and_open_icon() {
    in_own_process(
        concat!(module_path!(), "::close_window_and_open_icon"),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            // Invalid window fails with ERROR_INVALID_WINDOW_HANDLE (1400).
            assert!(!CloseWindow(ctx, HWND::null()));
            assert_eq!(crate::kernel32::last_error(), 1400);
            assert!(!OpenIcon(ctx, HWND::from_raw(0x7777)));
            assert_eq!(crate::kernel32::last_error(), 1400);

            // Top-level window: CloseWindow minimizes it; OpenIcon restores it.
            let top = create_win(ctx, 0x10cf_0000, HWND::null()); // WS_OVERLAPPEDWINDOW | WS_VISIBLE
            assert!(!top.is_null());
            ShowWindow(ctx, top, 5);
            assert!(!IsIconic(ctx, top));
            assert!(!OpenIcon(ctx, top));

            assert!(CloseWindow(ctx, top));
            assert!(IsIconic(ctx, top));

            // Minimizing an already iconic window still returns TRUE.
            assert!(CloseWindow(ctx, top));
            assert!(IsIconic(ctx, top));

            // OpenIcon restores the minimized window.
            assert!(OpenIcon(ctx, top));
            assert!(!IsIconic(ctx, top));
            assert!(!OpenIcon(ctx, top));

            // Child window: CloseWindow refuses WS_CHILD and does not minimize it.
            let child = create_win(ctx, 0x5000_0000, top); // WS_CHILD | WS_VISIBLE
            assert!(!child.is_null());
            assert!(!CloseWindow(ctx, child));
            assert!(!IsIconic(ctx, child));

            DestroyWindow(ctx, child);
            DestroyWindow(ctx, top);
        },
    );
}
