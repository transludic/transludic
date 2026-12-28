// SPDX-License-Identifier: Apache-2.0
//! Second review: sizes that come together with a state the program's window has already, a state
//! changed under a display mode, and which window goes back to maximized.
use super::*;

/// The program maximized its window, which the host's doesn't show (issue 3597); now the user
/// maximizes the host's. SDL's "resized" and "maximized" are one message: its size is told.
#[test]
fn maximized_by_the_user_after_the_program() {
    in_own_process(
        concat!(module_path!(), "::maximized_by_the_user_after_the_program"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let sizes = Sizes::default();
            let hwnd = window(ctx, &sizes, (0, 0));
            ShowWindow(ctx, hwnd, 3); // SW_SHOWMAXIMIZED
            pump(ctx);
            sizes.borrow_mut().clear();
            host_sizes(1000, 700);
            message::enqueue_host_message(Resized);
            message::enqueue_host_message(Restored { maximized: true });
            pump(ctx);
            assert_eq!(
                (sizes.take(), vulkan_extent(hwnd), host_client()),
                (
                    vec![("maximized", 1000, 700)],
                    Some((1000, 700)),
                    Some((1000, 700))
                )
            );
        },
    );
}

/// The user sizes the window, minimizes it and brings it back before the program looks for
/// messages: the new size is told.
#[test]
fn sized_minimized_and_back_at_once() {
    in_own_process(
        concat!(module_path!(), "::sized_minimized_and_back_at_once"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default(), (0, 0));
            host_sizes(500, 350);
            for e in [Resized, Minimized, Restored { maximized: false }] {
                message::enqueue_host_message(e);
            }
            pump(ctx);
            assert_eq!(
                (vulkan_extent(hwnd), host_client()),
                (Some((500, 350)), Some((500, 350)))
            );
        },
    );
}

/// The user maximized; the program made its window normal, which the host's doesn't show; the user
/// brings the host's back to normal: its size is told.
#[test]
fn restored_by_the_user_after_the_program() {
    in_own_process(
        concat!(module_path!(), "::restored_by_the_user_after_the_program"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default(), (0, 0));
            host_sizes(1000, 700);
            message::enqueue_host_message(Restored { maximized: true });
            pump(ctx);
            ShowWindow(ctx, hwnd, 9); // SW_RESTORE
            pump(ctx);
            host_sizes(500, 350);
            message::enqueue_host_message(Resized);
            message::enqueue_host_message(Restored { maximized: false });
            pump(ctx);
            assert_eq!(
                (vulkan_extent(hwnd), host_client()),
                (Some((500, 350)), Some((500, 350)))
            );
        },
    );
}

/// "Under a display mode the picture has the mode's size" (vulkan.rs sized_by_user), also when the
/// user maximizes the window or brings it back.
#[test]
fn maximized_under_a_display_mode() {
    in_own_process(
        concat!(module_path!(), "::maximized_under_a_display_mode"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default(), (0, 0));
            resize_host_window(ctx, 640, 480);
            let before = client(ctx, hwnd);
            let mut after = vec![];
            for (size, maximized) in [((1000, 700), true), ((500, 350), false)] {
                host_sizes(size.0, size.1);
                message::enqueue_host_message(Restored { maximized });
                pump(ctx);
                after.push(client(ctx, hwnd));
            }
            assert_eq!(after, [before; 2], "maximized, restored");
        },
    );
}

/// A window that was maximized when the user minimized it, that the program made normal since, and
/// minimized itself: the user brings it back as a normal one (Microsoft,
/// WINDOWPLACEMENT WPF_RESTORETOMAXIMIZED: "This setting is only valid the next time the window is
/// restored. It does not change the default restoration behavior.").
#[test]
fn back_to_normal_after_the_programs_own_restore() {
    in_own_process(
        concat!(
            module_path!(),
            "::back_to_normal_after_the_programs_own_restore"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default(), (0, 0));
            ShowWindow(ctx, hwnd, 3); // SW_SHOWMAXIMIZED
            pump(ctx);
            message::enqueue_host_message(Minimized);
            pump(ctx);
            for _ in 0..2 {
                ShowWindow(ctx, hwnd, 9); // SW_RESTORE: maximized, normal
                pump(ctx);
            }
            assert!(!IsIconic(ctx, hwnd) && !IsZoomed(ctx, hwnd));
            ShowWindow(ctx, hwnd, 6); // SW_MINIMIZE
            message::deliver_host_focus(ctx);
            assert!(IsIconic(ctx, hwnd));
            message::enqueue_host_message(Restored { maximized: false });
            message::deliver_host_focus(ctx);
            assert_eq!(
                (IsIconic(ctx, hwnd), IsZoomed(ctx, hwnd)),
                (false, false),
                "minimized, maximized"
            );
        },
    );
}

/// The user maximizes the host's window while the program's is hidden; then the program shows its
/// window: what Vulkan is told fits the native window.
#[test]
fn sized_while_hidden_then_shown() {
    in_own_process(
        concat!(module_path!(), "::sized_while_hidden_then_shown"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default(), (0, 0));
            ShowWindow(ctx, hwnd, 0); // SW_HIDE
            pump(ctx);
            host_sizes(1000, 700);
            message::enqueue_host_message(Resized);
            message::enqueue_host_message(Restored { maximized: true });
            message::deliver_host_focus(ctx);
            ShowWindow(ctx, hwnd, 5); // SW_SHOW
            message::deliver_host_focus(ctx);
            let extent = vulkan_extent(hwnd);
            assert_eq!(extent, host_client(), "the extent, the native window");
        },
    );
}

fn states(ctx: &mut Context, hwnd: HWND) -> (bool, bool) {
    (IsIconic(ctx, hwnd), IsZoomed(ctx, hwnd))
}

/// Program and user both maximized the window; the user minimizes the host's and brings that back
/// as a normal one: what the user's window is counts, not what it was.
#[test]
fn back_to_normal_when_the_hosts_is() {
    in_own_process(
        concat!(module_path!(), "::back_to_normal_when_the_hosts_is"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default(), (0, 0));
            for (e, state) in [
                (Restored { maximized: true }, (false, true)),
                (Minimized, (true, true)),
                (Restored { maximized: false }, (false, false)),
            ] {
                message::enqueue_host_message(e);
                message::deliver_host_focus(ctx);
                assert_eq!(states(ctx, hwnd), state, "minimized, maximized");
            }
        },
    );
}

/// The program maximized its window and the user minimized the host's: a size that comes
/// meanwhile doesn't make the window forget that it goes back to maximized.
#[test]
fn back_to_maximized_after_a_size() {
    in_own_process(
        concat!(module_path!(), "::back_to_maximized_after_a_size"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default(), (0, 0));
            ShowWindow(ctx, hwnd, 3); // SW_SHOWMAXIMIZED
            pump(ctx);
            for (e, minimized) in [
                (Minimized, true),
                (Resized, true),
                (Restored { maximized: false }, false),
            ] {
                message::enqueue_host_message(e);
                message::deliver_host_focus(ctx);
                assert_eq!(IsIconic(ctx, hwnd), minimized);
            }
            assert_eq!(states(ctx, hwnd), (false, true), "minimized, maximized");
        },
    );
}

/// GDI drawing and a dialog in a window that has a Vulkan surface: not shown, and that is logged.
#[test]
fn drawing_over_vulkan_is_logged() {
    static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    struct Lines;
    impl log::Log for Lines {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            SAID.lock().unwrap().push(r.args().to_string());
        }
        fn flush(&self) {}
    }
    in_own_process(
        concat!(module_path!(), "::drawing_over_vulkan_is_logged"),
        || {
            log::set_logger(&Lines).unwrap();
            log::set_max_level(log::LevelFilter::Warn);
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            window(ctx, &Sizes::default(), (0, 0));
            let said = |part: &str| SAID.lock().unwrap().iter().any(|l| l.contains(part));
            let note = || vulkan::note_2d(lock().window.as_ref().unwrap(), Some("Disk full"));
            note();
            assert!(!said("Vulkan surface: not shown") && !said("Disk full"));
            // (What sets it is host's: its tests x11_* and sdl_tests_window.rs.)
            lock().window.as_ref().unwrap().host.pretend_hidden();
            note();
            assert!(said("Vulkan surface: not shown") && said("Disk full"));
        },
    );
}
