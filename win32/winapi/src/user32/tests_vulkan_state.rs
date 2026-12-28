// SPDX-License-Identifier: Apache-2.0
//! The frame and state of a window that Vulkan may draw in are the host window's, too (deusex-web
//! issue 3597). Expected values: Microsoft's pages of ShowWindow and WM_SIZE, "Window Styles".
//! Without a display, or on SDL's dummy one, which keeps no states: what the host's window is told.
//! (host's sdl_tests_state.rs has it with an X server.)
use super::*;
use host::WindowState::{Maximized, Minimized as Iconic, Normal};

const SW_SHOWMAXIMIZED: u32 = 3;
const SW_MINIMIZE: u32 = 6;
const SW_RESTORE: u32 = 9;
const GWL_STYLE: i32 = -16;

/// Caption, a frame to size it by, covers the display, the state last given.
fn frame() -> (bool, bool, bool, Option<host::WindowState>) {
    lock().window.as_ref().unwrap().host.frame()
}

#[test]
fn the_programs_states() {
    in_own_process(concat!(module_path!(), "::the_programs_states"), || {
        let mut ctx = context_without_display();
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        let sizes = Sizes::default();
        let hwnd = window(ctx, &sizes, (0, 0));
        for (show, state, said, name) in [
            (
                SW_SHOWMAXIMIZED,
                Maximized,
                Restored { maximized: true },
                "maximized",
            ),
            (
                SW_RESTORE,
                Normal,
                Restored { maximized: false },
                "restored",
            ),
            (SW_MINIMIZE, Iconic, Minimized, "minimized"),
            (
                SW_RESTORE,
                Normal,
                Restored { maximized: false },
                "restored",
            ),
        ] {
            sizes.borrow_mut().clear();
            ShowWindow(ctx, hwnd, show);
            assert_eq!(frame().3, Some(state), "the host's window after {show}");
            // SDL tells of it: the program heard it from ShowWindow already.
            message::enqueue_host_message(said);
            pump(ctx);
            let told: Vec<_> = sizes.borrow().iter().map(|s| s.0).collect();
            assert_eq!(told, [name], "after {show}");
        }
        // The same from the user is told.
        sizes.borrow_mut().clear();
        message::enqueue_host_message(Minimized);
        pump(ctx);
        message::enqueue_host_message(Restored { maximized: false });
        pump(ctx);
        let told: Vec<_> = sizes.borrow().iter().map(|s| s.0).collect();
        assert_eq!(told, ["minimized", "restored"]);
    });
}

/// Minimized while maximized, and restored: maximized again (Microsoft, WINDOWPLACEMENT,
/// WPF_RESTORETOMAXIMIZED), the program's window and the host's.
#[test]
#[ignore = "deusex-web issue 3349"]
fn restored_to_maximized() {
    in_own_process(concat!(module_path!(), "::restored_to_maximized"), || {
        let mut ctx = context_without_display();
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        let hwnd = window(ctx, &Sizes::default(), (0, 0));
        for show in [SW_SHOWMAXIMIZED, SW_MINIMIZE, SW_RESTORE] {
            ShowWindow(ctx, hwnd, show);
        }
        assert!(IsZoomed(ctx, hwnd));
        assert_eq!(frame().3, Some(Maximized));
    });
}

/// A program's borderless fullscreen, there and back twice: the style, then the size.
#[test]
fn the_screens_size_without_a_caption() {
    in_own_process(
        concat!(module_path!(), "::the_screens_size_without_a_caption"),
        || {
            const WS_POPUP: u32 = 0x8000_0000;
            const SWP_FRAMECHANGED: u32 = 0x20;
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default(), (0, 0));
            let (w, h) = screen();
            for _ in 0..2 {
                SetWindowLongA(ctx, hwnd, GWL_STYLE, WS_POPUP | WS_VISIBLE);
                assert!(SetWindowPos(
                    ctx,
                    hwnd,
                    0,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    SWP_FRAMECHANGED
                ));
                assert_eq!(frame(), (false, false, true, None));
                pump(ctx);
                assert_eq!(vulkan_extent(hwnd), Some((w, h)));
                SetWindowLongA(ctx, hwnd, GWL_STYLE, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
                assert!(SetWindowPos(
                    ctx,
                    hwnd,
                    0,
                    10,
                    10,
                    300,
                    200,
                    SWP_FRAMECHANGED
                ));
                assert_eq!(frame(), (true, true, false, None));
                pump(ctx);
            }
            // Smaller than the screen: no frame, but it doesn't cover the display.
            SetWindowLongA(ctx, hwnd, GWL_STYLE, WS_POPUP | WS_VISIBLE);
            assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 300, 200, SWP_FRAMECHANGED));
            assert_eq!(frame(), (false, false, false, None));
        },
    );
}

/// Without vulkan-1 the host's window has the frame it always had, and no state.
#[test]
fn as_ever_without_vulkan() {
    in_own_process(concat!(module_path!(), "::as_ever_without_vulkan"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let hwnd = window(ctx, &Sizes::default(), (0, 0));
        let before = frame();
        for show in [SW_SHOWMAXIMIZED, SW_MINIMIZE, SW_RESTORE, SW_RESTORE] {
            ShowWindow(ctx, hwnd, show);
        }
        SetWindowLongA(ctx, hwnd, GWL_STYLE, 0x8000_0000 | WS_VISIBLE);
        let (w, h) = screen();
        assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, w as i32, h as i32, 0x20));
        assert_eq!(frame(), before);
        assert_eq!(before, (true, false, false, None));
    });
}
