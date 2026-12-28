// SPDX-License-Identifier: Apache-2.0
//! Review of deusex-web issue 3597, end to end: a Vulkan program's calls, the host's window and a
//! window manager (host/src/sdl_tests_wm.c) on an X server. Expected values: what the program asked
//! for last is what the host's window has, and what the program's own window measures (Vulkan's
//! surface extent; the specification: on Win32 it is the window's client size); what each of those
//! calls makes of a window: user32_state_size.wine.txt (recorded under Wine 12).
use super::*;
use std::ffi::c_void;

const SW_SHOWMAXIMIZED: u32 = 3;
const SW_MINIMIZE: u32 = 6;
const SW_RESTORE: u32 = 9;
const GWL_STYLE: i32 = -16;
const WS_POPUP: u32 = 0x8000_0000;
const WS_MAXIMIZE: u32 = 0x0100_0000;
const SWP_FRAMECHANGED: u32 = 0x20;

unsafe extern "C" {
    fn SDL_GetWindows(n: *mut i32) -> *mut *mut c_void;
    fn SDL_free(p: *mut c_void);
    fn SDL_MinimizeWindow(w: *mut c_void) -> bool;
    fn SDL_MaximizeWindow(w: *mut c_void) -> bool;
    fn SDL_RestoreWindow(w: *mut c_void) -> bool;
    fn SDL_SetWindowFullscreen(w: *mut c_void, on: bool) -> bool;
    fn SDL_GetWindowFlags(w: *mut c_void) -> u64;
    fn SDL_GetWindowSize(w: *mut c_void, x: *mut i32, y: *mut i32) -> bool;
}

struct Wm(std::process::Child);

impl Drop for Wm {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `slow`: it takes that many milliseconds over covering the screen.
fn wm(slow: u32) -> Wm {
    let src =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../host/src/sdl_tests_wm.c");
    let exe = std::env::temp_dir().join(format!("sdl_wm_u_{}", std::process::id()));
    let cc = std::process::Command::new("cc")
        .args(["-O1", &format!("-DSLOW_MS={slow}"), "-o"])
        .args([&exe, &src])
        .arg("-lX11")
        .status();
    assert!(cc.unwrap().success());
    let mut child = std::process::Command::new(&exe)
        .stdout(std::process::Stdio::piped())
        // (Else it would keep the test's output open when that is aborted.)
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    let out = child.stdout.take().unwrap();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(out), &mut ready).unwrap();
    std::fs::remove_file(&exe).unwrap();
    assert_eq!(ready, "ready\n");
    Wm(child)
}

fn sdl_window() -> *mut c_void {
    unsafe {
        let mut n = 0;
        let all = SDL_GetWindows(&mut n);
        assert_eq!(n, 1);
        let window = *all;
        SDL_free(all.cast());
        window
    }
}

fn fullscreen() -> bool {
    unsafe { SDL_GetWindowFlags(sdl_window()) & 1 != 0 }
}

/// The host's window now.
fn native() -> (u32, u32) {
    let (mut w, mut h) = (0, 0);
    assert!(unsafe { SDL_GetWindowSize(sdl_window(), &mut w, &mut h) });
    (w as u32, h as u32)
}

/// The program looks for messages for a while.
fn settle(ctx: &mut Context) {
    for _ in 0..60 {
        pump(ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn x11(test: &str, slow: u32, f: impl FnOnce(&mut Context, HWND, &Sizes)) {
    in_own_process_with_env(
        test,
        &[
            ("SDL_VIDEO_DRIVER", "x11"),
            ("SDL_RENDER_DRIVER", "software"),
        ],
        || {
            let _wm = wm(slow);
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let sizes = Sizes::default();
            let hwnd = window(ctx, &sizes, (0, 0));
            settle(ctx);
            sizes.borrow_mut().clear();
            f(ctx, hwnd, &sizes);
        },
    );
}

fn style(ctx: &mut Context, hwnd: HWND) -> u32 {
    GetWindowLongA(ctx, hwnd, GWL_STYLE) as u32
}

fn place(ctx: &mut Context, hwnd: HWND, [x, y, w, h]: [i32; 4]) {
    assert!(SetWindowPos(ctx, hwnd, 0, x, y, w, h, SWP_FRAMECHANGED));
}

/// (the surface's extent, the host's window, whether that covers the display)
fn all(hwnd: HWND) -> ((u32, u32), (u32, u32), bool) {
    (vulkan_extent(hwnd).unwrap(), native(), fullscreen())
}

fn cover(ctx: &mut Context, hwnd: HWND) -> (u32, u32) {
    let (w, h) = screen();
    let old = style(ctx, hwnd);
    SetWindowLongA(ctx, hwnd, GWL_STYLE, old & !WS_OVERLAPPEDWINDOW | WS_POPUP);
    place(ctx, hwnd, [0, 0, w as i32, h as i32]);
    (w, h)
}

fn uncover(ctx: &mut Context, hwnd: HWND, rect: [i32; 4]) {
    let old = style(ctx, hwnd);
    SetWindowLongA(ctx, hwnd, GWL_STYLE, old & !WS_POPUP | WS_OVERLAPPEDWINDOW);
    place(ctx, hwnd, rect);
}

macro_rules! name {
    ($n:literal) => {
        concat!(module_path!(), "::", $n)
    };
}

/// The usual ways, which hold.
#[test]
#[ignore = "needs an X server"]
fn x11u_there_and_back() {
    x11(name!("x11u_there_and_back"), 0, |ctx, hwnd, _| {
        for _ in 0..2 {
            let s = cover(ctx, hwnd);
            settle(ctx);
            assert_eq!(all(hwnd), (s, s, true));
            // The program minimizes itself when it loses the focus, and the user brings it back.
            ShowWindow(ctx, hwnd, SW_MINIMIZE);
            settle(ctx);
            assert!(IsIconic(ctx, hwnd));
            unsafe { SDL_RestoreWindow(sdl_window()) };
            settle(ctx);
            assert!(!IsIconic(ctx, hwnd));
            assert_eq!(all(hwnd), (s, s, true));
            uncover(ctx, hwnd, [10, 10, 400, 300]);
            settle(ctx);
            let (extent, native, full) = all(hwnd);
            assert_eq!((extent, full), (native, false));
            assert!(extent.0 < 401 && extent.1 < 301);
        }
    });
}

/// The user maximized it; the program covers the display (its style keeps WS_MAXIMIZE), and is a
/// window of its own size again.
#[test]
#[ignore = "needs an X server"]
fn x11u_covers_from_maximized() {
    x11(
        name!("x11u_covers_from_maximized"),
        0,
        |ctx, hwnd, sizes| {
            unsafe { SDL_MaximizeWindow(sdl_window()) };
            settle(ctx);
            assert!(IsZoomed(ctx, hwnd));
            sizes.borrow_mut().clear();
            let s = cover(ctx, hwnd);
            settle(ctx);
            assert_eq!(all(hwnd), (s, s, true));
            assert!(
                IsZoomed(ctx, hwnd),
                "nobody restored it: {:?}",
                sizes.borrow()
            );
        },
    );
}

#[test]
#[ignore = "needs an X server"]
fn x11u_windowed_after_maximized_and_covering() {
    x11(
        name!("x11u_windowed_after_maximized_and_covering"),
        0,
        |ctx, hwnd, sizes| {
            unsafe { SDL_MaximizeWindow(sdl_window()) };
            settle(ctx);
            // (Its style of its own making, without WS_MAXIMIZE.)
            let (w, h) = screen();
            SetWindowLongA(ctx, hwnd, GWL_STYLE, WS_POPUP | WS_VISIBLE);
            place(ctx, hwnd, [0, 0, w as i32, h as i32]);
            settle(ctx);
            sizes.borrow_mut().clear();
            SetWindowLongA(ctx, hwnd, GWL_STYLE, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
            place(ctx, hwnd, [10, 10, 400, 300]);
            let asked = client(ctx, hwnd);
            settle(ctx);
            let asked = (asked.0 as u32, asked.1 as u32);
            assert_eq!(all(hwnd), (asked, asked, false), "{:?}", sizes.borrow());
            assert!(!IsZoomed(ctx, hwnd));
        },
    );
}

/// The program maximizes its window, and gives it a size after that.
#[test]
#[ignore = "needs an X server"]
fn x11u_sized_after_maximizing() {
    x11(
        name!("x11u_sized_after_maximizing"),
        0,
        |ctx, hwnd, sizes| {
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            settle(ctx);
            sizes.borrow_mut().clear();
            place(ctx, hwnd, [10, 10, 400, 300]);
            let asked = client(ctx, hwnd);
            settle(ctx);
            let asked = (asked.0 as u32, asked.1 as u32);
            assert_eq!(all(hwnd), (asked, asked, false), "{:?}", sizes.borrow());
        },
    );
}

/// The window manager's own key for it (KWin, i3, Sway) takes the window off the display; the
/// program covers it again.
#[test]
#[ignore = "needs an X server"]
fn x11u_covers_again() {
    x11(name!("x11u_covers_again"), 0, |ctx, hwnd, sizes| {
        let s = cover(ctx, hwnd);
        settle(ctx);
        unsafe { SDL_SetWindowFullscreen(sdl_window(), false) };
        settle(ctx);
        assert!(!fullscreen());
        place(ctx, hwnd, [0, 0, s.0 as i32, s.1 as i32]);
        settle(ctx);
        assert_eq!(all(hwnd), (s, s, true), "{:?}", sizes.borrow());
    });
}

/// WM_GETMINMAXINFO: ptMaxSize is the size a window has maximized.
#[test]
#[ignore = "deusex-web issue 3349; needs an X server"]
fn x3349_maximized_to_the_programs_size() {
    x11(
        name!("x3349_maximized_to_the_programs_size"),
        0,
        |ctx, hwnd, _| {
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    if a[1] == WM_GETMINMAXINFO {
                        ctx.memory
                            .write::<[u32; 2]>(a[3].wrapping_add(8), [500, 400]);
                    }
                    ctx.cpu.regs.eax = 0;
                }))
            });
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            let first = client(ctx, hwnd);
            settle(ctx);
            let last = client(ctx, hwnd);
            assert!(
                first.0 <= 500 && first.1 <= 400,
                "deusex-web issue 3349: {first:?}"
            );
            assert_eq!(first, last);
            assert_eq!(all(hwnd).0, all(hwnd).1);
        },
    );
}

/// Made maximized (CreateWindow's WS_MAXIMIZE), the host's window is, too.
#[test]
#[ignore = "deusex-web issue 1628; needs an X server"]
fn x1628_made_maximized() {
    x11(name!("x1628_made_maximized"), 0, |ctx, hwnd, _| {
        DestroyWindow(ctx, hwnd);
        settle(ctx);
        let hwnd = CreateWindowExA(
            ctx,
            0,
            Ptr::new(NAME),
            Ptr::new(0),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_MAXIMIZE,
            10,
            10,
            CW::from_abi(300),
            CW::from_abi(200),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        );
        settle(ctx);
        assert!(IsZoomed(ctx, hwnd));
        let flags = unsafe { SDL_GetWindowFlags(sdl_window()) };
        let (extent, native, _) = all(hwnd);
        assert_eq!(extent, native);
        assert!(flags & 0x80 != 0, "SDL_WINDOW_MAXIMIZED");
    });
}

/// The user minimizes and restores a window that the program maximized; and one that covers.
#[test]
#[ignore = "needs an X server"]
fn x11u_the_user_and_the_programs_maximized() {
    x11(
        name!("x11u_the_user_and_the_programs_maximized"),
        0,
        |ctx, hwnd, sizes| {
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            settle(ctx);
            let max = all(hwnd);
            assert_eq!(max.0, max.1);
            for i in 0..2 {
                unsafe { SDL_MinimizeWindow(sdl_window()) };
                settle(ctx);
                assert!(IsIconic(ctx, hwnd));
                unsafe { SDL_RestoreWindow(sdl_window()) };
                settle(ctx);
                assert!(IsZoomed(ctx, hwnd), "{:?}", sizes.borrow());
                assert_eq!(all(hwnd), max);
            }
        },
    );
}

/// As x11u_covers_again, for a program that keeps the size it chose (WM_WINDOWPOSCHANGING, as
/// `window`'s `smallest`): either both have the display's size, or both the other.
#[test]
#[ignore = "needs an X server"]
fn x11u_covers_again_by_itself() {
    x11(
        name!("x11u_covers_again_by_itself"),
        0,
        |ctx, hwnd, sizes| {
            let s = cover(ctx, hwnd);
            settle(ctx);
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    if a[1] == WM_WINDOWPOSCHANGING {
                        let mut pos: [u32; 7] = ctx.memory.read(a[3]);
                        if pos[6] & 1 == 0 {
                            (pos[4], pos[5]) = s;
                            ctx.memory.write(a[3], pos);
                        }
                    }
                    ctx.cpu.regs.eax = 0;
                }))
            });
            unsafe { SDL_SetWindowFullscreen(sdl_window(), false) };
            settle(ctx);
            let (extent, native, _) = all(hwnd);
            assert_eq!(extent, native, "{:?}", sizes.borrow());
        },
    );
}

/// The usual toggle (its style keeps WS_MAXIMIZE), from a window that the user maximized: there,
/// and back to the rectangle it had.
#[test]
#[ignore = "needs an X server"]
fn x11u_there_and_back_from_maximized() {
    x11(
        name!("x11u_there_and_back_from_maximized"),
        0,
        |ctx, hwnd, sizes| {
            unsafe { SDL_MaximizeWindow(sdl_window()) };
            settle(ctx);
            let before = all(hwnd);
            assert_eq!(before.0, before.1);
            assert!(GetWindowRect(ctx, hwnd, Ptr::<RECT>::new(RC)));
            let r: [i32; 4] = ctx.memory.read(RC);
            for _ in 0..2 {
                let s = cover(ctx, hwnd);
                settle(ctx);
                assert_eq!(all(hwnd), (s, s, true));
                uncover(ctx, hwnd, [r[0], r[1], r[2] - r[0], r[3] - r[1]]);
                settle(ctx);
                assert_eq!(all(hwnd), before, "{:?}", sizes.borrow());
            }
        },
    );
}

/// The window manager takes 300 ms to take the window off the display: the size asked for then is
/// the one it gets.
#[test]
#[ignore = "needs an X server"]
fn x11u_windowed_slowly() {
    x11(name!("x11u_windowed_slowly"), 300, |ctx, hwnd, sizes| {
        let s = cover(ctx, hwnd);
        for _ in 0..3 {
            settle(ctx);
        }
        assert_eq!(all(hwnd), (s, s, true));
        sizes.borrow_mut().clear();
        uncover(ctx, hwnd, [10, 10, 600, 500]);
        let asked = client(ctx, hwnd);
        for _ in 0..3 {
            settle(ctx);
        }
        let asked = (asked.0 as u32, asked.1 as u32);
        assert_eq!(all(hwnd), (asked, asked, false), "{:?}", sizes.borrow());
    });
}

/// The program maximizes and restores its window; it answers WM_PAINT with ValidateRect.
#[test]
#[ignore = "deusex-web issue 3172; needs an X server"]
fn x3172_maximized_and_restored_by_the_program() {
    x11(
        name!("x3172_maximized_and_restored_by_the_program"),
        0,
        |ctx, hwnd, sizes| {
            let before = all(hwnd);
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            settle(ctx);
            ShowWindow(ctx, hwnd, SW_RESTORE);
            settle(ctx);
            assert_eq!(all(hwnd), before, "{:?}", sizes.borrow());
        },
    );
}

/// Without any of this: a window made smaller while all of it waits to be painted.
#[test]
#[ignore = "deusex-web issue 3172"]
fn smaller_with_a_paint_waiting() {
    in_own_process(name!("smaller_with_a_paint_waiting"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let hwnd = window(ctx, &Sizes::default(), (0, 0));
        assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 900, 700, 0));
        pump(ctx);
        InvalidateRect(ctx, hwnd, Ptr::new(0), true);
        assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 300, 200, 0));
        pump(ctx);
    });
}

#[path = "tests_vulkan_state_x11_r2.rs"]
mod r2;
