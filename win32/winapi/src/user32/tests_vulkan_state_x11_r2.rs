// SPDX-License-Identifier: Apache-2.0
//! Second round of the review of deusex-web issue 3597, as tests_vulkan_state_x11.rs.
use super::*;

const WS_CAPTION: u32 = 0x00c0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_MINIMIZEBOX: u32 = 0x0002_0000;
const PS: u32 = 0x1_0f00;

/// What a test saw, also when it passes.
fn note(test: &str, what: std::fmt::Arguments) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("R2X_NOTES") {
        let mut f = std::fs::File::options()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(f, "{}: {what}", test.rsplit("::").next().unwrap()).unwrap();
    }
}

/// `x11` with a heap for pictures as large as the screen, and a window manager that refuses to
/// maximize ("m") or to cover the screen ("c"), or takes its time to minimize ("i300"),
/// size ("s300") or maximize ("x300") a window.
fn x11_heap(test: &str, slow: u32, habit: &str, f: impl FnOnce(&mut Context, HWND, &Sizes)) {
    in_own_process_with_env(
        test,
        &[
            ("SDL_VIDEO_DRIVER", "x11"),
            ("SDL_RENDER_DRIVER", "software"),
            ("WM_REFUSES", habit),
            ("WM_SLOW", habit),
        ],
        || {
            let _wm = wm(slow);
            let mut ctx = context_of(0x800_0000);
            // SAFETY: as in `context`.
            unsafe { envvar::remove_var("THESEUS_HEADLESS") };
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x7f0_0000);
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let sizes = Sizes::default();
            let hwnd = window(ctx, &sizes, (0, 0));
            settle_painting(ctx);
            sizes.borrow_mut().clear();
            f(ctx, hwnd, &sizes);
            if IsWindow(ctx, hwnd) {
                note(
                    test,
                    format_args!("end {:?} {:?}", all(hwnd), sizes.borrow()),
                );
            }
        },
    );
}

/// As `settle`, for a program that paints (issue 3172 is about one that only validates).
fn settle_painting(ctx: &mut Context) {
    for _ in 0..100 {
        for _ in 0..100 {
            if !PeekMessageA(ctx, Ptr::new(MSG_AT), HWND::null(), 0, 0, PM_REMOVE) {
                break;
            }
            let [hwnd, message]: [u32; 2] = ctx.memory.read(MSG_AT);
            if message == 0xf {
                let hwnd = HWND::from_raw(hwnd);
                BeginPaint(ctx, hwnd, Ptr::new(PS));
                EndPaint(ctx, hwnd, Ptr::new(PS));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// A window with a caption that can't be sized: the size it has maximized is the host's, too
/// (the screen's, as any; so has Wine 12).
fn without_a_sizing_border(name: &str, slow: u32) {
    x11_heap(name, slow, "", |ctx, hwnd, sizes| {
        SetWindowLongA(
            ctx,
            hwnd,
            GWL_STYLE,
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE,
        );
        place(ctx, hwnd, [10, 10, 400, 300]);
        settle_painting(ctx);
        let (extent, native, _) = all(hwnd);
        assert_eq!(extent, native);
        ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
        settle_painting(ctx);
        let (extent, native, _) = all(hwnd);
        note(
            name,
            format_args!("maximized: {extent:?} {native:?} {:?}", sizes.borrow()),
        );
        assert!(
            extent.0 > 1200,
            "maximized to the screen: {:?}",
            sizes.borrow()
        );
        assert_eq!(extent, native, "maximized {:?}", sizes.borrow());
        ShowWindow(ctx, hwnd, SW_RESTORE);
        settle_painting(ctx);
        let (extent, native, _) = all(hwnd);
        assert_eq!(extent, native, "restored {:?}", sizes.borrow());
    });
}

#[test]
#[ignore = "deusex-web issue 3663; needs an X server"]
fn x3663_maximized_without_a_sizing_border() {
    without_a_sizing_border(name!("x3663_maximized_without_a_sizing_border"), 0);
}

#[test]
#[ignore = "needs an X server"]
fn r2x_maximized_and_restored() {
    x11_heap(
        name!("r2x_maximized_and_restored"),
        0,
        "",
        |ctx, hwnd, sizes| {
            let before = all(hwnd);
            for _ in 0..2 {
                ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
                settle_painting(ctx);
                let max = all(hwnd);
                assert_eq!(max.0, max.1, "{:?}", sizes.borrow());
                assert!(max.0.0 > 1200);
                ShowWindow(ctx, hwnd, SW_RESTORE);
                settle_painting(ctx);
                assert_eq!(all(hwnd), before, "{:?}", sizes.borrow());
                assert!(!IsZoomed(ctx, hwnd));
            }
        },
    );
}

/// CreateWindow without a caption, of the display's size.
#[test]
#[ignore = "needs an X server"]
fn r2x_made_covering() {
    x11_heap(name!("r2x_made_covering"), 0, "", |ctx, hwnd, sizes| {
        DestroyWindow(ctx, hwnd);
        settle(ctx);
        let (w, h) = screen();
        let hwnd = CreateWindowExA(
            ctx,
            0,
            Ptr::new(NAME),
            Ptr::new(0),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            CW::from_abi(w),
            CW::from_abi(h),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        );
        settle(ctx);
        assert_eq!(all(hwnd), ((w, h), (w, h), true), "{:?}", sizes.borrow());
    });
}

/// The program minimizes itself while it covers the display and becomes a window with a frame
/// meanwhile; the user brings it back.
fn framed_while_minimized(name: &str, slow: u32) {
    x11_heap(name, slow, "", |ctx, hwnd, sizes| {
        cover(ctx, hwnd);
        for _ in 0..2 {
            settle(ctx);
        }
        assert!(fullscreen());
        ShowWindow(ctx, hwnd, SW_MINIMIZE);
        settle(ctx);
        assert!(IsIconic(ctx, hwnd));
        let old = style(ctx, hwnd);
        SetWindowLongA(ctx, hwnd, GWL_STYLE, old & !WS_POPUP | WS_OVERLAPPEDWINDOW);
        const SWP_NOSIZE_NOMOVE: u32 = 3;
        SetWindowPos(
            ctx,
            hwnd,
            0,
            0,
            0,
            0,
            0,
            SWP_NOSIZE_NOMOVE | SWP_FRAMECHANGED,
        );
        settle(ctx);
        sizes.borrow_mut().clear();
        unsafe { SDL_RestoreWindow(sdl_window()) };
        for _ in 0..3 {
            settle_painting(ctx);
        }
        let (extent, native, full) = all(hwnd);
        note(
            name,
            format_args!("back: {extent:?} {native:?} {full} {:?}", sizes.borrow()),
        );
        assert!(!IsIconic(ctx, hwnd), "the user brought it back");
        assert_eq!((extent, full), (native, false));
    });
}

#[test]
#[ignore = "needs an X server"]
fn r2x_framed_while_minimized() {
    framed_while_minimized(name!("r2x_framed_while_minimized"), 0);
}

#[test]
#[ignore = "needs an X server"]
fn r2x_framed_while_minimized_slowly() {
    framed_while_minimized(name!("r2x_framed_while_minimized_slowly"), 300);
}

/// vulkan-1 is loaded after the window was made: what the program does then is no user's doing.
#[test]
#[ignore = "needs an X server"]
fn r2x_vulkan_loaded_later() {
    in_own_process_with_env(
        name!("r2x_vulkan_loaded_later"),
        &[
            ("SDL_VIDEO_DRIVER", "x11"),
            ("SDL_RENDER_DRIVER", "software"),
        ],
        || {
            let _wm = wm(0);
            let mut ctx = context();
            let ctx = &mut ctx;
            let sizes = Sizes::default();
            let hwnd = window(ctx, &sizes, (0, 0));
            settle(ctx);
            vulkan_loaded(ctx);
            settle(ctx);
            sizes.borrow_mut().clear();
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            place(ctx, hwnd, [10, 10, 400, 300]);
            let asked = client(ctx, hwnd);
            settle_painting(ctx);
            let asked = (asked.0 as u32, asked.1 as u32);
            assert_eq!(all(hwnd), (asked, asked, false), "{:?}", sizes.borrow());
            assert!(
                IsZoomed(ctx, hwnd),
                "nobody restored it: {:?}",
                sizes.borrow()
            );
        },
    );
}

/// The same with vulkan-1 loaded first.
#[test]
#[ignore = "needs an X server"]
fn r2x_maximized_and_sized_at_once() {
    x11_heap(
        name!("r2x_maximized_and_sized_at_once"),
        0,
        "",
        |ctx, hwnd, sizes| {
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            place(ctx, hwnd, [10, 10, 400, 300]);
            let asked = client(ctx, hwnd);
            settle_painting(ctx);
            let asked = (asked.0 as u32, asked.1 as u32);
            assert_eq!(all(hwnd), (asked, asked, false), "{:?}", sizes.borrow());
            assert!(
                IsZoomed(ctx, hwnd),
                "nobody restored it: {:?}",
                sizes.borrow()
            );
        },
    );
}

/// As x11u_windowed_after_maximized_and_covering, with a slow window manager.
#[test]
#[ignore = "needs an X server"]
fn r2x_windowed_after_maximized_and_covering_slowly() {
    x11_heap(
        name!("r2x_windowed_after_maximized_and_covering_slowly"),
        300,
        "",
        |ctx, hwnd, sizes| {
            unsafe { SDL_MaximizeWindow(sdl_window()) };
            settle(ctx);
            let s = cover(ctx, hwnd);
            for _ in 0..3 {
                settle_painting(ctx);
            }
            assert_eq!(all(hwnd), (s, s, true), "{:?}", sizes.borrow());
            assert!(
                IsZoomed(ctx, hwnd),
                "nobody restored it: {:?}",
                sizes.borrow()
            );
            sizes.borrow_mut().clear();
            uncover(ctx, hwnd, [10, 10, 400, 300]);
            let asked = client(ctx, hwnd);
            for _ in 0..3 {
                settle_painting(ctx);
            }
            let asked = (asked.0 as u32, asked.1 as u32);
            assert_eq!(all(hwnd), (asked, asked, false), "{:?}", sizes.borrow());
        },
    );
}

/// The window manager doesn't maximize windows (i3, Sway): then the program's window has no other
/// size than the one it shows.
#[test]
#[ignore = "needs an X server"]
fn r2x_maximizing_refused() {
    x11_heap(
        name!("r2x_maximizing_refused"),
        0,
        "m",
        |ctx, hwnd, sizes| {
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            for _ in 0..4 {
                settle_painting(ctx);
            }
            let (extent, native, _) = all(hwnd);
            assert_eq!(extent, native, "{:?}", sizes.borrow());
        },
    );
}

/// The same for covering the display.
#[test]
#[ignore = "deusex-web issue 3664; needs an X server"]
fn x3664_covering_refused() {
    x11_heap(
        name!("x3664_covering_refused"),
        0,
        "c",
        |ctx, hwnd, sizes| {
            cover(ctx, hwnd);
            for _ in 0..4 {
                settle_painting(ctx);
            }
            let (extent, native, _) = all(hwnd);
            assert_eq!(extent, native, "{:?}", sizes.borrow());
        },
    );
}

/// It refused to maximize the window; the user minimizes that a while later, and it stays so.
#[test]
#[ignore = "needs an X server"]
fn r2x_minimized_after_maximizing_refused() {
    x11_heap(
        name!("r2x_minimized_after_maximizing_refused"),
        0,
        "m",
        |ctx, hwnd, sizes| {
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            settle_painting(ctx);
            unsafe { SDL_MinimizeWindow(sdl_window()) };
            settle_painting(ctx);
            let flags = unsafe { SDL_GetWindowFlags(sdl_window()) };
            assert!(
                flags & 0x40 != 0,
                "SDL_WINDOW_MINIMIZED {flags:x} {:?}",
                sizes.borrow()
            );
            assert!(IsIconic(ctx, hwnd));
        },
    );
}

fn ends_within(seconds: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(seconds));
        eprintln!("still not back after {seconds} s");
        std::process::abort();
    });
}

unsafe extern "C" {
    fn SDL_SetWindowSize(w: *mut c_void, x: i32, y: i32) -> bool;
}

/// The user covers the display with a window that has a caption (KWin's, i3's and Sway's key for
/// it, macOS's green button), and takes it off again.
#[test]
#[ignore = "needs an X server"]
fn r2x_covered_by_the_user() {
    let name = name!("r2x_covered_by_the_user");
    x11_heap(name, 0, "", |ctx, hwnd, sizes| {
        let before = all(hwnd);
        let s = screen();
        unsafe { SDL_SetWindowFullscreen(sdl_window(), true) };
        for _ in 0..2 {
            settle_painting(ctx);
        }
        note(
            name,
            format_args!("covered: {:?} {:?}", all(hwnd), sizes.borrow()),
        );
        assert_eq!(all(hwnd), (s, s, true), "{:?}", sizes.borrow());
        unsafe { SDL_SetWindowFullscreen(sdl_window(), false) };
        for _ in 0..2 {
            settle_painting(ctx);
        }
        assert_eq!(all(hwnd), before, "{:?}", sizes.borrow());
    });
}

/// The user goes on sizing the window while the program answers to the size before.
#[test]
#[ignore = "needs an X server"]
fn r2x_sized_by_the_user_meanwhile() {
    x11_heap(
        name!("r2x_sized_by_the_user_meanwhile"),
        0,
        "",
        |ctx, hwnd, _| {
            let mut once = false;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    if a[1] == WM_WINDOWPOSCHANGING && !std::mem::replace(&mut once, true) {
                        unsafe { SDL_SetWindowSize(sdl_window(), 860, 500) };
                    }
                    ctx.cpu.regs.eax = 0;
                }))
            });
            unsafe { SDL_SetWindowSize(sdl_window(), 830, 500) };
            for _ in 0..2 {
                settle_painting(ctx);
            }
            assert_eq!(all(hwnd), ((860, 500), (860, 500), false));
        },
    );
}

/// The program gives its window another size and the one before again; the window manager takes
/// 300 ms for each.
#[test]
#[ignore = "needs an X server"]
fn r2x_sized_there_and_back_slowly() {
    x11_heap(
        name!("r2x_sized_there_and_back_slowly"),
        0,
        "s300",
        |ctx, hwnd, sizes| {
            place(ctx, hwnd, [10, 10, 400, 300]);
            for _ in 0..2 {
                settle_painting(ctx);
            }
            let first = all(hwnd);
            assert_eq!(first.0, first.1);
            sizes.borrow_mut().clear();
            place(ctx, hwnd, [10, 10, 600, 500]);
            place(ctx, hwnd, [10, 10, 400, 300]);
            for _ in 0..3 {
                settle_painting(ctx);
            }
            assert_eq!(all(hwnd), first, "{:?}", sizes.borrow());
        },
    );
}

/// From covering the display to a maximized window with a caption.
#[test]
#[ignore = "needs an X server"]
fn r2x_maximized_from_covering() {
    let name = name!("r2x_maximized_from_covering");
    x11_heap(name, 0, "", |ctx, hwnd, sizes| {
        cover(ctx, hwnd);
        for _ in 0..2 {
            settle_painting(ctx);
        }
        assert!(fullscreen());
        SetWindowLongA(ctx, hwnd, GWL_STYLE, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
        ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
        for _ in 0..2 {
            settle_painting(ctx);
        }
        let flags = unsafe { SDL_GetWindowFlags(sdl_window()) };
        let (extent, native, full) = all(hwnd);
        note(
            name,
            format_args!(
                "{extent:?} {native:?} {full} {flags:x} {:?}",
                sizes.borrow()
            ),
        );
        assert_eq!((extent, full), (native, false), "{:?}", sizes.borrow());
        assert!(
            flags & 0x80 != 0,
            "SDL_WINDOW_MAXIMIZED {flags:x} {native:?}"
        );
    });
}

/// The program minimizes its window, which takes the window manager 300 ms, and takes its frame
/// off right after that.
#[test]
#[ignore = "needs an X server"]
fn r2y_frame_while_minimizing_slowly() {
    let name = name!("r2y_frame_while_minimizing_slowly");
    x11_heap(name, 0, "i300", |ctx, hwnd, sizes| {
        ends_within(20);
        ShowWindow(ctx, hwnd, SW_MINIMIZE);
        let old = style(ctx, hwnd);
        SetWindowLongA(ctx, hwnd, GWL_STYLE, old & !WS_OVERLAPPEDWINDOW | WS_POPUP);
        SetWindowPos(ctx, hwnd, 0, 0, 0, 0, 0, 3 | SWP_FRAMECHANGED);
        eprintln!("back from SetWindowPos");
        for _ in 0..2 {
            settle_painting(ctx);
        }
        assert!(IsIconic(ctx, hwnd), "{:?}", sizes.borrow());
        let flags = unsafe { SDL_GetWindowFlags(sdl_window()) };
        assert!(flags & 0x40 != 0, "SDL_WINDOW_MINIMIZED {flags:x}");
    });
}

/// The program's window stops covering the display, which takes the window manager 300 ms; the user
/// minimizes it meanwhile.
#[test]
#[ignore = "needs an X server"]
fn r2z_minimized_while_uncovering_slowly() {
    let name = name!("r2z_minimized_while_uncovering_slowly");
    x11_heap(name, 300, "", |ctx, hwnd, sizes| {
        cover(ctx, hwnd);
        for _ in 0..3 {
            settle_painting(ctx);
        }
        assert!(fullscreen());
        ends_within(20);
        uncover(ctx, hwnd, [10, 10, 600, 500]);
        eprintln!("the user minimizes");
        unsafe { SDL_MinimizeWindow(sdl_window()) };
        for _ in 0..3 {
            settle_painting(ctx);
        }
        let flags = unsafe { SDL_GetWindowFlags(sdl_window()) };
        assert!(flags & 0x40 != 0, "SDL_WINDOW_MINIMIZED {flags:x}");
        assert!(
            IsIconic(ctx, hwnd),
            "the user minimized it: {:?}",
            sizes.borrow()
        );
    });
}

/// The program maximizes its window, which takes the window manager 300 ms: the size it has until
/// then is none that the program asks for.
#[test]
#[ignore = "needs an X server"]
fn r2x_maximized_slowly() {
    let name = name!("r2x_maximized_slowly");
    x11_heap(name, 0, "x300", |ctx, hwnd, sizes| {
        ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
        for _ in 0..3 {
            settle_painting(ctx);
        }
        let flags = unsafe { SDL_GetWindowFlags(sdl_window()) };
        let (extent, native, _) = all(hwnd);
        assert!(
            flags & 0x80 != 0,
            "SDL_WINDOW_MAXIMIZED {flags:x} {native:?}"
        );
        assert_eq!(extent, native, "{:?}", sizes.borrow());
        assert!(IsZoomed(ctx, hwnd));
    });
}
