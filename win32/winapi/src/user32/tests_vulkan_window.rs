// SPDX-License-Identifier: Apache-2.0
//! What a program hears when the user sizes or minimizes its window while it uses Vulkan, its
//! screen and DPI, and that a program that doesn't has all of that as before (deusex-web
//! plans/VULKAN.md 4.4). Expected values: Microsoft's pages of WM_SIZE, WM_WINDOWPOSCHANGED,
//! IsIconic, SetProcessDpiAwarenessContext and GetDpiForWindow. Each test in its own process, on
//! SDL's dummy display.

use runtime::Context;

use crate::{
    FromABIParam, Ptr, RECT,
    gdi32::GetDeviceCapsArg,
    kernel32::{last_error, set_last_error},
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0400;
const WCX: u32 = 0x1_0900;
const RC: u32 = 0x1_0a00;
const MSG_AT: u32 = 0x1_0b00;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WM_WINDOWPOSCHANGED: u32 = 0x47;
const WM_NCCREATE: u32 = 0x81;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOZORDER: u32 = 0x4;
const PM_REMOVE: u32 = 1;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

/// Each WM_WINDOWPOSCHANGED with a new size: its cx and cy.
type Sizes = std::rc::Rc<std::cell::RefCell<Vec<(i32, i32)>>>;

/// `shown`: on SDL's dummy display instead of none.
fn context(shown: bool) -> Context {
    let ctx = context_of(0x20_0000);
    if shown {
        // SAFETY: in its own process, before the host's first use.
        unsafe { envvar::remove_var("THESEUS_HEADLESS") };
    }
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn window(ctx: &mut Context, sizes: &Sizes) -> HWND {
    let sizes = sizes.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            if a[1] == WM_WINDOWPOSCHANGED {
                let pos: [u32; 7] = ctx.memory.read(a[3]);
                if pos[6] & SWP_NOSIZE == 0 {
                    sizes.borrow_mut().push((pos[4] as i32, pos[5] as i32));
                }
            }
            ctx.cpu.regs.eax = u32::from(matches!(a[1], WM_NCCREATE | 0x13)); // and WM_QUERYOPEN
        }))
    });
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"VulkanWindowTest\0");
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
    for _ in 0..1000 {
        if !PeekMessageA(ctx, Ptr::new(MSG_AT), HWND::null(), 0, 0, PM_REMOVE) {
            return;
        }
        // Asked for again until the window is valid.
        let [hwnd, message]: [u32; 2] = ctx.memory.read(MSG_AT);
        if message == WM_PAINT {
            ValidateRect(ctx, HWND::from_raw(hwnd), Ptr::new(0));
        }
    }
    panic!("the queue doesn't become empty");
}

fn client(ctx: &mut Context, hwnd: HWND) -> (i32, i32) {
    assert!(GetClientRect(ctx, hwnd, Ptr::<RECT>::new(RC)));
    let r: [i32; 4] = ctx.memory.read(RC);
    (r[2] - r[0], r[3] - r[1])
}

/// The user sizes the host's window: SDL's has the size, and says so.
fn user_sizes(width: u32, height: u32) {
    if let Some(w) = lock().window.as_mut() {
        w.host.resize(width, height);
    }
    message::enqueue_host_message(host::Message::Resized);
}

#[test]
fn sized_by_the_user() {
    in_own_process(concat!(module_path!(), "::sized_by_the_user"), || {
        let mut ctx = context(true);
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        let sizes = Sizes::default();
        let hwnd = window(ctx, &sizes);
        let (w, h) = client(ctx, hwnd);
        let frame = (300 - w, 200 - h);
        sizes.borrow_mut().clear();

        // SDL often says it twice (the size, the size in pixels).
        user_sizes(640, 480);
        message::enqueue_host_message(host::Message::Resized);
        pump(ctx);
        assert_eq!(client(ctx, hwnd), (640, 480));
        assert_eq!(vulkan_extent(hwnd), Some((640, 480)));
        assert_eq!(*sizes.borrow(), [(640 + frame.0, 480 + frame.1)], "once");

        // The program's own new size comes back from the host: nothing more to say.
        let flags = SWP_NOMOVE | SWP_NOZORDER;
        assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 500, 400, flags));
        sizes.borrow_mut().clear();
        message::enqueue_host_message(host::Message::Resized);
        pump(ctx);
        assert_eq!(*sizes.borrow(), []);
        assert_eq!(client(ctx, hwnd), (500 - frame.0, 400 - frame.1));

        // The user's size waits while the program sets another: the later one holds.
        user_sizes(320, 200);
        assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 700, 500, flags));
        sizes.borrow_mut().clear();
        message::enqueue_host_message(host::Message::Resized);
        pump(ctx);
        assert_eq!(*sizes.borrow(), []);
        assert_eq!(client(ctx, hwnd), (700 - frame.0, 500 - frame.1));
    });
}

#[test]
fn minimized_by_the_user() {
    in_own_process(concat!(module_path!(), "::minimized_by_the_user"), || {
        let mut ctx = context(true);
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        let sizes = Sizes::default();
        let hwnd = window(ctx, &sizes);
        let before = client(ctx, hwnd);

        let user = |ctx: &mut Context, m| {
            message::enqueue_host_message(m);
            pump(ctx);
        };
        user(ctx, host::Message::Minimized);
        assert!(IsIconic(ctx, hwnd));
        assert_eq!(vulkan_extent(hwnd), Some((0, 0)));
        // While it is minimized the host window's size says nothing.
        user(ctx, host::Message::Resized);
        assert!(IsIconic(ctx, hwnd));
        user(ctx, host::Message::Restored { maximized: false });
        assert!(!IsIconic(ctx, hwnd) && !IsZoomed(ctx, hwnd));
        assert_eq!(client(ctx, hwnd), before);
        user(ctx, host::Message::Restored { maximized: true });
        assert!(IsZoomed(ctx, hwnd));

        // The program did it itself: the host's echo changes nothing, sends nothing.
        ShowWindow(ctx, hwnd, 9 /* SW_RESTORE */);
        sizes.borrow_mut().clear();
        user(ctx, host::Message::Restored { maximized: false });
        assert_eq!(*sizes.borrow(), []);
        assert_eq!(client(ctx, hwnd), before);

        assert!(DestroyWindow(ctx, hwnd));
        assert_eq!(vulkan_extent(hwnd), None, "the surface is lost");
    });
}

#[test]
fn screen_and_dpi() {
    in_own_process(concat!(module_path!(), "::screen_and_dpi"), || {
        let mut ctx = context(true);
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        let d = host::display().expect("SDL's dummy display");
        assert_eq!(screen(), (d.width, d.height));
        let caps = |c| crate::gdi32::device_caps(c);
        assert_eq!(caps(GetDeviceCapsArg::HORZRES), d.width as i32);
        assert_eq!(caps(GetDeviceCapsArg::VERTRES), d.height as i32);

        // Nothing declared: unaware, whatever the display is.
        assert!(!IsProcessDPIAware(ctx));
        assert_eq!(GetDpiForSystem(ctx), 96);
        assert!(!SetProcessDpiAwarenessContext(ctx, 0));
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        assert!(SetProcessDpiAwarenessContext(ctx, -4));
        assert!(!SetProcessDpiAwarenessContext(ctx, -1), "only once");
        assert_eq!(last_error(), ERROR_ACCESS_DENIED);
        // (The rest of these: deusex-web tools/wineprobe/user32_dpi_declared.wine.txt.)
        set_last_error(0xdead);
        assert!(SetProcessDPIAware(ctx), "TRUE, though it changes nothing");
        assert_eq!(last_error(), ERROR_ACCESS_DENIED);
        assert!(IsProcessDPIAware(ctx));
        let dpi = (96. * d.scale).round() as u32;
        assert_eq!(GetDpiForSystem(ctx), dpi);
        assert_eq!(caps(GetDeviceCapsArg::LOGPIXELSX), dpi as i32);
        let hwnd = window(ctx, &Sizes::default());
        assert_eq!(GetDpiForWindow(ctx, hwnd), dpi);
        set_last_error(0xdead);
        assert_eq!(GetDpiForWindow(ctx, HWND::from_raw(0xdead)), 0);
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
    });
}

/// A display of another size and scale than the usual 1024 x 768 at 96 DPI.
#[test]
fn a_dense_display() {
    in_own_process(concat!(module_path!(), "::a_dense_display"), || {
        let mut ctx = context(true);
        let ctx = &mut ctx;
        vulkan_loaded(ctx);
        host::pretend_display(host::Display {
            width: 3000,
            height: 2000,
            scale: 2.,
        });
        assert_eq!(screen(), (3000, 2000));
        let caps = |c| crate::gdi32::device_caps(c);
        assert_eq!(caps(GetDeviceCapsArg::HORZRES), 3000);
        assert_eq!(caps(GetDeviceCapsArg::VERTRES), 2000);
        // Microsoft, GetDpiForSystem: 96 to an unaware program.
        assert_eq!(GetDpiForSystem(ctx), 96);
        assert_eq!(caps(GetDeviceCapsArg::LOGPIXELSX), 96);
        assert!(SetProcessDpiAwarenessContext(ctx, -4));
        host::pretend_display(host::Display {
            width: 3000,
            height: 2000,
            scale: 2.,
        });
        assert_eq!(GetDpiForSystem(ctx), 192);
        // The first declaration holds, whoever makes the second.
        assert!(!declare_dpi_awareness(ctx, Awareness::Unaware));
        assert_eq!(declared_dpi_awareness(ctx), Some(Awareness::PerMonitorV2));
        assert_eq!(GetDpiForSystem(ctx), 192);
    });
}

/// Another thread makes a Vulkan surface on a window with a 2D picture: it waits for SDL's thread,
/// which uses user32 meanwhile.
#[test]
fn a_surface_waits_without_user32() {
    in_own_process(
        concat!(module_path!(), "::a_surface_waits_without_user32"),
        || {
            let mut ctx = context(true);
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default());
            if let Some(w) = lock().window.as_mut() {
                let mut s = w.host.create_surface(2, 1);
                s.set_pixels(&[1, 2, 3, 255, 4, 5, 6, 255], 8);
                w.host.render(&mut s);
            }
            let other = std::thread::spawn(move || vulkan_window(hwnd).map(|_| ()));
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert!(IsWindow(ctx, hwnd));
            drop(lock());
            while !other.is_finished() {
                pump(ctx);
                std::thread::yield_now();
            }
            // (The dummy display's window is no surface's; but the picture was taken down in time.)
            let e = other.join().unwrap().unwrap_err();
            assert!(e.contains("no surface for SDL's video driver"), "{e}");
        },
    );
}

/// Microsoft, WS_THICKFRAME (WS_SIZEBOX): "The window has a sizing border."
#[test]
fn only_a_sizing_border_is_sized() {
    in_own_process(
        concat!(module_path!(), "::only_a_sizing_border_is_sized"),
        || {
            const GWL_STYLE: i32 = -16;
            const WS_THICKFRAME: u32 = 0x0004_0000;
            let mut ctx = context(true);
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default());
            let resizable = || lock().window.as_ref().map(|w| w.host.resizable());
            assert_eq!(resizable(), Some(true));
            let fixed = (WS_OVERLAPPEDWINDOW | WS_VISIBLE) & !WS_THICKFRAME;
            SetWindowLongA(ctx, hwnd, GWL_STYLE, fixed);
            // Microsoft, SetWindowLong: a frame's new style counts from SetWindowPos on.
            const SWP_FRAMECHANGED: u32 = 0x20;
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED;
            assert!(SetWindowPos(ctx, hwnd, 0, 0, 0, 0, 0, flags));
            assert_eq!(resizable(), Some(false));
        },
    );
}

/// While a display mode is set the picture has the mode's size, whatever the user does; and a
/// size told after the player left and came back is told, too.
#[test]
fn sizes_with_a_mode_and_with_the_focus() {
    in_own_process(
        concat!(module_path!(), "::sizes_with_a_mode_and_with_the_focus"),
        || {
            let mut ctx = context(true);
            let ctx = &mut ctx;
            vulkan_loaded(ctx);
            let hwnd = window(ctx, &Sizes::default());
            for m in [host::Message::Deactivate, host::Message::Activate] {
                message::enqueue_host_message(m);
            }
            user_sizes(500, 350);
            pump(ctx);
            assert_eq!(client(ctx, hwnd), (500, 350));
            message::enqueue_host_message(host::Message::Minimized);
            message::enqueue_host_message(host::Message::Deactivate);
            message::enqueue_host_message(host::Message::Resized);
            pump(ctx);
            assert!(IsIconic(ctx, hwnd), "the change before the focus is told");
            message::enqueue_host_message(host::Message::Activate);
            message::enqueue_host_message(host::Message::Restored { maximized: false });
            pump(ctx);
            assert_eq!(client(ctx, hwnd), (500, 350));

            resize_host_window(ctx, 640, 480);
            let before = client(ctx, hwnd);
            user_sizes(900, 700);
            pump(ctx);
            assert_eq!(client(ctx, hwnd), before);
        },
    );
}

/// A program without vulkan-1, on the same display: what it was always told.
#[test]
fn without_vulkan_as_ever() {
    in_own_process(concat!(module_path!(), "::without_vulkan_as_ever"), || {
        let mut ctx = context(true);
        let ctx = &mut ctx;
        let caps = |c| crate::gdi32::device_caps(c);
        let told = |ctx: &mut Context| {
            [
                system_metric(0),
                system_metric(1),
                caps(GetDeviceCapsArg::HORZRES),
                caps(GetDeviceCapsArg::VERTRES),
                caps(GetDeviceCapsArg::LOGPIXELSX),
                caps(GetDeviceCapsArg::LOGPIXELSY),
                GetDpiForSystem(ctx) as i32,
            ]
        };
        // Main's fixed values (its default screen; no display is asked).
        let as_ever = [1024, 768, 1024, 768, 96, 96, 96];
        assert_eq!(told(ctx), as_ever);
        assert!(SetProcessDPIAware(ctx));
        assert_eq!(told(ctx), as_ever, "DPI awareness changes nothing here yet");

        assert!(!uses_vulkan());
        assert!(!surface_in_use());
        assert_eq!(host::display(), None);
        let sizes = Sizes::default();
        let hwnd = window(ctx, &sizes);
        let before = client(ctx, hwnd);
        assert_eq!(told(ctx), as_ever);
        assert_eq!(client(ctx, hwnd), before);
        assert!(!IsIconic(ctx, hwnd));
    });
}

/// A message box can't be seen while Vulkan draws in the window (issue 3575): for a player it
/// fails at once (Microsoft, MessageBox: zero if the function fails) instead of waiting for a
/// click. Boxes answered by a rule, and those without Vulkan, stay as they are.
#[test]
fn message_box_over_vulkan() {
    in_own_process(concat!(module_path!(), "::message_box_over_vulkan"), || {
        const MB_YESNO: u32 = 4;
        const IDYES: u32 = 6;
        const IDNO: u32 = 7;
        let mut ctx = context(true);
        let ctx = &mut ctx;
        let (text, caption, wide) = (NAME, NAME + 0x20, NAME + 0x40);
        crate::guest::write_bytes(&mut ctx.memory, text, b"Proceed?\0");
        crate::guest::write_bytes(&mut ctx.memory, caption, b"Question\0");
        crate::guest::write_bytes(&mut ctx.memory, wide, b"Q\0\0\0");
        let boxes = |ctx: &mut Context| {
            let null = HWND::null();
            [
                MessageBoxA(ctx, null, Ptr::new(text), Ptr::new(caption), MB_YESNO),
                MessageBoxW(ctx, null, Ptr::new(wide), Ptr::new(wide), MB_YESNO),
            ]
        };
        // SAFETY (each set_var here): in its own process, single-threaded.
        unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
        vulkan::TEST_SURFACE.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(boxes(ctx), [0, 0], "a player's box");
        unsafe { envvar::set_var("THESEUS_DIALOG", "") };
        unsafe { envvar::set_var("THESEUS_DIALOG_AUTO", "*:No") };
        assert_eq!(boxes(ctx), [IDNO, IDNO], "answered by a rule");
        unsafe { envvar::set_var("THESEUS_DIALOG", "fake") };
        assert_eq!(boxes(ctx), [IDYES, IDYES], "the default button");
    });
}
