//! user32 minor fixes from the 2026-12-09 retro review (issues 1029-1032), each failing before
//! its fix. Expected values from Microsoft docs or Wine, cited per test.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_2, CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// Issue 1029. Wine: dlls/kernelbase/string.c CharUpperA (CharUpperBuffA: code page 1252 to
/// UTF-16, uppercased, back): "café" is "CAFÉ", ÿ (0xff) is Ÿ (0x9f).
#[test]
fn char_upper_a_is_cp1252() {
    let mut ctx = crate::test_util::context_of(0x2_0000);
    let at = 0x1_3000; // (above 0xffff: a pointer, not a character)
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        at,
        b"caf\xe9 \xff\0"
    ));
    CharUpperA(&mut ctx, at);
    assert_eq!(ctx.memory.read::<[u8; 7]>(at), *b"CAF\xc9 \x9f\0");
    assert_eq!(CharUpperA(&mut ctx, 0xe9), 0xc9);
    // The bytes 1252 leaves undefined stay themselves (Wine's c_1252.nls maps them to U+0081
    // and the like and back), not '?'.
    for b in [0x81u32, 0x8d, 0x8f, 0x90, 0x9d] {
        assert_eq!(CharUpperA(&mut ctx, b), b);
    }
}

/// Issue 1030. Microsoft (GetSystemMetrics docs): SM_CXVIRTUALSCREEN/SM_CYVIRTUALSCREEN are
/// the virtual screen's size, the screen's with one monitor; the maximized and max-track sizes
/// follow the screen too (the 640x480 table's 648x460 and 652x492 offsets).
#[test]
fn metrics_follow_the_screen() {
    in_own_process(
        concat!(module_path!(), "::metrics_follow_the_screen"),
        || {
            unsafe { envvar::set_var("THESEUS_SCREEN", "1024x768") };
            let mut ctx = crate::test_util::context();
            let m = |ctx: &mut Context, i: u32| GetSystemMetrics(ctx, i);
            assert_eq!((m(&mut ctx, 0), m(&mut ctx, 1)), (1024, 768));
            assert_eq!((m(&mut ctx, 78), m(&mut ctx, 79)), (1024, 768));
            assert_eq!((m(&mut ctx, 61), m(&mut ctx, 62)), (1032, 748));
            assert_eq!((m(&mut ctx, 59), m(&mut ctx, 60)), (1036, 780));
        },
    );
}

/// Register an ANSI class `name` whose procedure answers WM_NCCREATE with TRUE.
fn class(ctx: &mut Context, name: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, STR, name);
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

fn create(ctx: &mut Context, class: &[u8], title: &[u8], style: u32, parent: HWND) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, STR, class);
    crate::guest::write_bytes(&mut ctx.memory, STR + 0x80, title);
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR),
        Ptr::new(STR + 0x80),
        style,
        0,
        0,
        CW::from_abi(8),
        CW::from_abi(8),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

/// Issue 1031. Wine: dlls/win32u/window.c NtUserFindWindowEx (the class and a title compared
/// without case; NULL title any) and dlls/user32/win.c EnumChildWindows (every descendant, the
/// last callback's result, FALSE with none): the program's own windows are found.
#[test]
fn find_and_enum_own_windows() {
    in_own_process(
        concat!(module_path!(), "::find_and_enum_own_windows"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let s = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
                    if addr == CALLBACK_2 {
                        s.borrow_mut().push(a[0]);
                        ctx.cpu.regs.eax = 1;
                    } else {
                        // The window procedure: DefWindowProcA (which keeps the title).
                        let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                        ctx.cpu.regs.eax =
                            DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
                    }
                }))
            });
            class(ctx, b"FindMe\0");
            let top = create(ctx, b"FindMe\0", b"Main Window\0", WS_POPUP, HWND::null());
            let kid = create(ctx, b"FindMe\0", b"kid\0", WS_CHILD, top);
            let grandkid = create(ctx, b"FindMe\0", b"\0", WS_CHILD, kid);

            let at = STR + 0x200;
            crate::guest::write_bytes(&mut ctx.memory, at, b"findme\0");
            crate::guest::write_bytes(&mut ctx.memory, at + 0x40, b"MAIN WINDOW\0");
            assert_eq!(FindWindowA(ctx, at, 0), top);
            assert_eq!(FindWindowA(ctx, at, at + 0x40), top);
            assert_eq!(FindWindowA(ctx, 0, at + 0x40), top);
            crate::guest::write_bytes(&mut ctx.memory, at + 0x80, b"Other\0");
            assert!(FindWindowA(ctx, at + 0x80, 0).is_null(), "no such class");
            assert_eq!(FindWindowExA(ctx, top, HWND::null(), at, 0), kid);
            assert!(FindWindowExA(ctx, top, kid, at, 0).is_null());
            // hWndChildAfter that isn't the parent's child: NULL (Wine find_window).
            assert!(FindWindowExA(ctx, top, grandkid, 0, 0).is_null());
            // A newer top-level window of the class is above the older: found first (Wine:
            // the desktop's children in z-order, a new top-level window linked at the top).
            let newer = create(ctx, b"FindMe\0", b"Second\0", WS_POPUP, HWND::null());
            assert_eq!(FindWindowA(ctx, at, 0), newer);
            assert_eq!(FindWindowExA(ctx, HWND::null(), newer, at, 0), top);

            assert!(EnumChildWindows(ctx, top, CALLBACK_2, 7.into()));
            assert_eq!(*seen.borrow(), vec![kid.to_raw(), grandkid.to_raw()]);
            seen.borrow_mut().clear();
            assert!(
                !EnumChildWindows(ctx, grandkid, CALLBACK_2, 7.into()),
                "no children: FALSE"
            );
            assert!(seen.borrow().is_empty());
        },
    );
}

/// Issue 1032. Wine: dlls/user32/win.c IsIconic (WS_MINIMIZE) and dlls/win32u/input.c
/// NtUserMapVirtualKeyEx (MAPVK_VSC_TO_VK_EX keeps left and right apart: scan code 0x2a is
/// VK_LSHIFT, 0x36 VK_RSHIFT).
#[test]
fn iconic_and_map_virtual_key_ex() {
    in_own_process(
        concat!(module_path!(), "::iconic_and_map_virtual_key_ex"),
        || {
            const WS_MINIMIZE: u32 = 0x2000_0000;
            let mut ctx = context();
            let ctx = &mut ctx;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
                    ctx.cpu.regs.eax = u32::from(matches!(a[1], 0x81 | 0x13)); // and WM_QUERYOPEN
                }))
            });
            class(ctx, b"Icon\0");
            let h = create(ctx, b"Icon\0", b"\0", WS_POPUP | WS_MINIMIZE, HWND::null());
            assert!(IsIconic(ctx, h));
            // Restored, it isn't iconic any more; minimized again, it is (Wine: show_window ->
            // NtUserMinMaximize; the review of issue 1032: nothing cleared WS_MINIMIZE).
            ShowWindow(ctx, h, 9); // SW_RESTORE
            assert!(!IsIconic(ctx, h));
            ShowWindow(ctx, h, 6); // SW_MINIMIZE
            assert!(IsIconic(ctx, h));
            ShowWindow(ctx, h, 1); // SW_SHOWNORMAL
            assert!(!IsIconic(ctx, h));
            let g = create(ctx, b"Icon\0", b"\0", WS_POPUP, HWND::null());
            assert!(!IsIconic(ctx, g));
            assert_eq!(MapVirtualKeyA(ctx, 0x2a, 3), 0xa0);
            assert_eq!(MapVirtualKeyA(ctx, 0x36, 3), 0xa1);
            assert_eq!(MapVirtualKeyA(ctx, 0x2a, 1), 0x10);
            // The 0xe0-prefixed right control and alt (Wine: NtUserMapVirtualKeyEx's
            // `code -= 0xdf00`): VK_RCONTROL and VK_RMENU, where plain 0x1d is VK_LCONTROL.
            assert_eq!(MapVirtualKeyA(ctx, 0x1d, 3), 0xa2);
            assert_eq!(MapVirtualKeyA(ctx, 0xe01d, 3), 0xa3);
            assert_eq!(MapVirtualKeyA(ctx, 0xe038, 3), 0xa5);
        },
    );
}
