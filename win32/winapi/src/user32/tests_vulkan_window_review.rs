// SPDX-License-Identifier: Apache-2.0
//! Review of what a Vulkan program hears when the user sizes, maximizes and restores its window
//! (deusex-web plans/VULKAN.md 4.4). Expected values: tools/wineprobe/user32_minimize.wine.txt (one
//! WM_WINDOWPOSCHANGED and one WM_SIZE, with the size the window has in its new state), and
//! Microsoft's pages of WM_SIZE and WM_GETMINMAXINFO. Each test in its own process, on SDL's dummy
//! display.

use runtime::Context;

use crate::{
    FromABIParam, Ptr, RECT,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process, in_own_process_with_env},
    user32::*,
};

const NAME: u32 = 0x1_0400;
const WCX: u32 = 0x1_0900;
const RC: u32 = 0x1_0a00;
const MSG_AT: u32 = 0x1_0b00;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WM_GETMINMAXINFO: u32 = 0x24;
const WM_WINDOWPOSCHANGING: u32 = 0x46;
const WM_WINDOWPOSCHANGED: u32 = 0x47;
const WM_NCCREATE: u32 = 0x81;
const SWP_NOCLIENTSIZE: u32 = 0x800;
const SWP_STATECHANGED: u32 = 0x8000;
const PM_REMOVE: u32 = 1;

/// Each WM_WINDOWPOSCHANGED that DefWindowProc answers with WM_SIZE: the SIZE_* and the client
/// size then. (tests_create_maximized.rs def_pos_changed: which do.)
type Sizes = std::rc::Rc<std::cell::RefCell<Vec<(&'static str, i32, i32)>>>;

/// On SDL's dummy display.
fn context() -> Context {
    let ctx = context_of(0x20_0000);
    // SAFETY: in its own process, before the host's first use (init_state is one).
    unsafe { envvar::remove_var("THESEUS_HEADLESS") };
    with_heap(ctx)
}

fn context_without_display() -> Context {
    with_heap(context_of(0x20_0000))
}

fn with_heap(ctx: Context) -> Context {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// `smallest`: the outer size the program allows (WM_GETMINMAXINFO's ptMinTrackSize; a
/// WM_WINDOWPOSCHANGING handler keeps to it as DefWindowProc does).
fn window(ctx: &mut Context, sizes: &Sizes, smallest: (u32, u32)) -> HWND {
    let sizes = sizes.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            match a[1] {
                WM_GETMINMAXINFO if smallest != (0, 0) => {
                    // MINMAXINFO: ptReserved, ptMaxSize, ptMaxPosition, ptMinTrackSize.
                    ctx.memory
                        .write::<[u32; 2]>(a[3].wrapping_add(24), [smallest.0, smallest.1]);
                }
                WM_WINDOWPOSCHANGING => {
                    let mut pos: [u32; 7] = ctx.memory.read(a[3]);
                    if pos[6] & 1 == 0 {
                        pos[4] = pos[4].max(smallest.0);
                        pos[5] = pos[5].max(smallest.1);
                        ctx.memory.write(a[3], pos);
                    }
                }
                WM_WINDOWPOSCHANGED => {
                    let pos: [u32; 7] = ctx.memory.read(a[3]);
                    if pos[6] & SWP_NOCLIENTSIZE == 0 || pos[6] & SWP_STATECHANGED != 0 {
                        let hwnd = HWND::from_raw(a[0]);
                        let state = match (IsIconic(ctx, hwnd), IsZoomed(ctx, hwnd)) {
                            (true, _) => "minimized",
                            (_, true) => "maximized",
                            _ => "restored",
                        };
                        let (w, h) = client(ctx, hwnd);
                        sizes.borrow_mut().push((state, w, h));
                    }
                }
                _ => {}
            }
            ctx.cpu.regs.eax = u32::from(matches!(a[1], WM_NCCREATE | 0x13)); // and WM_QUERYOPEN
        }))
    });
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"VulkanReview\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, NAME, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        WS_OVERLAPPEDWINDOW | WS_VISIBLE,
        10,
        10,
        CW::from_abi(300),
        CW::from_abi(200),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    pump(ctx);
    hwnd
}

fn pump(ctx: &mut Context) {
    const WM_PAINT: u32 = 0xf;
    let mut last = [0; 2];
    for _ in 0..1000 {
        if !PeekMessageA(ctx, Ptr::new(MSG_AT), HWND::null(), 0, 0, PM_REMOVE) {
            return;
        }
        last = ctx.memory.read(MSG_AT);
        let [hwnd, message] = last;
        if message == WM_PAINT {
            ValidateRect(ctx, HWND::from_raw(hwnd), Ptr::new(0));
        }
    }
    panic!("the queue doesn't become empty: window, message {last:x?}");
}

fn client(ctx: &mut Context, hwnd: HWND) -> (i32, i32) {
    assert!(GetClientRect(ctx, hwnd, Ptr::<RECT>::new(RC)));
    let r: [i32; 4] = ctx.memory.read(RC);
    (r[2] - r[0], r[3] - r[1])
}

fn host_client() -> Option<(u32, u32)> {
    let st = lock();
    st.window.as_ref()?.host.client_size()
}

fn host_sizes(width: u32, height: u32) {
    if let Some(w) = lock().window.as_mut() {
        w.host.resize(width, height);
    }
}

use host::Message::{Minimized, Resized, Restored};

/// The user maximizes: SDL's window has the display's size and SDL says so in either order; Windows
/// sends one WM_SIZE, with that size.
#[test]
fn maximized_by_the_user() {
    in_own_process(concat!(module_path!(), "::maximized_by_the_user"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        let sizes = Sizes::default();
        let hwnd = window(ctx, &sizes, (0, 0));
        let before = client(ctx, hwnd);
        let mut said = vec![];
        for events in [
            [Restored { maximized: true }, Resized],
            [Resized, Restored { maximized: true }],
        ] {
            host_sizes(1000, 700);
            for e in events {
                message::enqueue_host_message(e);
            }
            pump(ctx);
            let up = std::mem::take(&mut *sizes.borrow_mut());
            host_sizes(before.0 as u32, before.1 as u32);
            for e in [Resized, Restored { maximized: false }] {
                message::enqueue_host_message(e);
            }
            pump(ctx);
            said.push([up, std::mem::take(&mut *sizes.borrow_mut())]);
        }
        let once = [
            vec![("maximized", 1000, 700)],
            vec![("restored", before.0, before.1)],
        ];
        assert_eq!(said, [once.clone(), once], "one WM_SIZE each");
    });
}

/// A maximized window minimized and brought back is maximized again: one WM_SIZE(SIZE_MAXIMIZED).
/// SDL (X11, macOS) says "restored", then "maximized".
#[test]
fn back_to_maximized() {
    in_own_process(concat!(module_path!(), "::back_to_maximized"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        let sizes = Sizes::default();
        let hwnd = window(ctx, &sizes, (0, 0));
        host_sizes(1000, 700);
        message::enqueue_host_message(Restored { maximized: true });
        pump(ctx);
        message::enqueue_host_message(Minimized);
        pump(ctx);
        assert!(IsIconic(ctx, hwnd));
        sizes.borrow_mut().clear();
        message::enqueue_host_message(Restored { maximized: false });
        message::enqueue_host_message(Restored { maximized: true });
        pump(ctx);
        assert!(IsZoomed(ctx, hwnd));
        assert_eq!(*sizes.borrow(), [("maximized", 1000, 700)]);
    });
}

/// The user makes the window smaller than the program allows, twice: the program's client area and
/// the native window (what a swapchain has to fit) are the same size after it.
#[test]
fn smaller_than_allowed() {
    in_own_process(concat!(module_path!(), "::smaller_than_allowed"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        let sizes = Sizes::default();
        let hwnd = window(ctx, &sizes, (300, 200));
        let smallest = client(ctx, hwnd);
        let mut after = vec![];
        for user in [(640, 480), (100, 80), (90, 70)] {
            host_sizes(user.0, user.1);
            message::enqueue_host_message(Resized);
            pump(ctx);
            after.push((vulkan_extent(hwnd), host_client()));
        }
        let small = Some((smallest.0 as u32, smallest.1 as u32));
        let large = Some((640, 480));
        assert_eq!(
            after,
            [(large, large), (small, small), (small, small)],
            "the surface's extent, the native window's size"
        );
    });
}

/// The Vulkan specification, VK_KHR_win32_surface: "The currentExtent of a Win32 surface must have
/// both width and height greater than 0, or both of them 0."
#[test]
fn extent_of_a_window_that_is_all_frame() {
    in_own_process(
        concat!(module_path!(), "::extent_of_a_window_that_is_all_frame"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default(), (0, 0));
            let mut wrong = vec![];
            for (w, h) in [(300, 10), (300, 27), (2, 200), (300, 200)] {
                // SWP_NOMOVE | SWP_NOZORDER
                assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, w, h, 0x6));
                pump(ctx);
                let extent = vulkan_extent(hwnd).unwrap();
                if (extent.0 == 0) != (extent.1 == 0) {
                    wrong.push(((w, h), extent));
                }
            }
            assert_eq!(
                wrong,
                [((0, 0), (0, 0)); 0],
                "the window's size, the extent"
            );
        },
    );
}

/// The program maximized its window; the user minimizes it and brings it back: maximized again
/// (Microsoft, WINDOWPLACEMENT WPF_RESTORETOMAXIMIZED; user32_minimize.wine.txt, OpenIcon of a
/// maximized window: WM_SIZE wparam=2). The host's window was never maximized, so SDL says a
/// plain "restored".
#[test]
fn back_to_the_programs_maximized() {
    in_own_process(
        concat!(module_path!(), "::back_to_the_programs_maximized"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let sizes = Sizes::default();
            let hwnd = window(ctx, &sizes, (0, 0));
            ShowWindow(ctx, hwnd, 3); // SW_SHOWMAXIMIZED
            pump(ctx);
            assert!(IsZoomed(ctx, hwnd));
            let (w, h) = client(ctx, hwnd);
            message::enqueue_host_message(Minimized);
            pump(ctx);
            sizes.borrow_mut().clear();
            message::enqueue_host_message(Restored { maximized: false });
            pump(ctx);
            assert_eq!(
                (IsIconic(ctx, hwnd), IsZoomed(ctx, hwnd), sizes.take()),
                (false, true, vec![("maximized", w, h)])
            );
        },
    );
}

/// The program hid its window (the host's stays on the screen): what the user does to that one
/// doesn't show the program's. Not recorded: on Windows the user can't reach a hidden window.
#[test]
fn hidden_stays_hidden() {
    in_own_process(concat!(module_path!(), "::hidden_stays_hidden"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        let hwnd = window(ctx, &Sizes::default(), (0, 0));
        ShowWindow(ctx, hwnd, 0); // SW_HIDE
        pump(ctx);
        assert!(!IsWindowVisible(ctx, hwnd));
        let mut shown = vec![];
        for e in [
            Minimized,
            Restored { maximized: false },
            Restored { maximized: true },
        ] {
            message::enqueue_host_message(e);
            message::deliver_host_focus(ctx);
            shown.push(IsWindowVisible(ctx, hwnd));
        }
        assert_eq!(shown, [false; 3], "minimized, restored, maximized");
    });
}

#[path = "tests_vulkan_window_review2.rs"]
mod second;

#[path = "tests_vulkan_state.rs"]
mod states;

#[cfg(target_os = "linux")]
#[path = "tests_vulkan_state_x11.rs"]
mod x11;
