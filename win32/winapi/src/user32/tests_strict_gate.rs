//! user32 functions the strict import gate flagged for StarCraft (starcraft, storm.dll,
//! standard.snp): EnumWindows and GetUpdateRgn implemented (Wine: dlls/user32/win.c
//! enum_windows, dlls/win32u/dce.c NtUserGetUpdateRgn); the dialog functions, which find no
//! controls here, and CreateCursor checked to behave as logged (faked).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_2, CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn window(ctx: &mut Context, style: u32, parent: HWND) -> HWND {
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(16),
        CW::from_abi(16),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

/// Wine: dlls/user32/win.c EnumWindows (the top-level windows, TRUE when every callback said
/// TRUE, the callback's FALSE stopping it and returned), NtUserGetUpdateRgn (ERROR for a handle
/// that isn't a region; the update area into the region and its type).
#[test]
fn enum_windows_and_update_rgn() {
    in_own_process(
        concat!(module_path!(), "::enum_windows_and_update_rgn"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let s = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
                    if addr == CALLBACK_2 {
                        s.borrow_mut().push(a[0]);
                        ctx.cpu.regs.eax = u32::from(a[1] != 0); // lParam 0: stop at once
                    } else {
                        let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                        ctx.cpu.regs.eax =
                            DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
                    }
                }))
            });
            crate::guest::write_bytes(&mut ctx.memory, STR, b"gate\0");
            let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
            ctx.memory.write(WCX, wcx);
            assert_ne!(RegisterClassExA(ctx, WCX), 0);
            let a = window(ctx, 0x8000_0000, HWND::null()); // WS_POPUP
            let kid = window(ctx, 0x4000_0000, a); // WS_CHILD
            let b = window(ctx, 0x9000_0000, HWND::null()); // WS_POPUP | WS_VISIBLE

            assert!(EnumWindows(ctx, CALLBACK_2, 1.into()));
            let tops = seen.borrow().clone();
            assert!(tops.contains(&a.to_raw()) && tops.contains(&b.to_raw()));
            assert!(!tops.contains(&kid.to_raw()), "a child isn't top-level");
            seen.borrow_mut().clear();
            assert!(
                !EnumWindows(ctx, CALLBACK_2, 0.into()),
                "the callback's FALSE"
            );
            assert_eq!(seen.borrow().len(), 1);
            // A NULL callback: FALSE, logged, not a host panic (Windows faults calling it).
            assert!(!EnumWindows(ctx, 0, 1.into()));
            assert!(!EnumChildWindows(ctx, a, 0, 1.into()));

            let rgn = crate::gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
            assert_eq!(GetUpdateRgn(ctx, b, 0x7777, false), crate::gdi32::RGN_ERROR);
            // b was created visible: all of it is to be painted.
            assert_eq!(
                GetUpdateRgn(ctx, b, rgn.to_raw(), false),
                crate::gdi32::SIMPLEREGION
            );
            let out = STR + 0x400;
            assert_eq!(crate::gdi32::GetRegionData(ctx, rgn, 48, out), 48);
            assert_eq!(ctx.memory.read::<[i32; 4]>(out + 32), [0, 0, 16, 16]);
        },
    );
}

/// The dialog item functions with no such control (Wine: dlls/user32/dialog.c, through
/// GetDlgItem's control: SendDlgItemMessageA 0, SetDlgItemTextA FALSE, GetDlgItemTextA 0 with an
/// empty string); DefDlgProcA does
/// DefWindowProcA's part; IsDialogMessageA is FALSE for a message not for the dialog and TRUE,
/// dispatched, for one that is (Wine: dlls/user32/dialog.c IsDialogMessageW); CreateCursor
/// gives a handle that isn't NULL. The last two logged with faked!.
#[test]
fn dialog_functions_and_cursor() {
    in_own_process(
        concat!(module_path!(), "::dialog_functions_and_cursor"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let c2 = calls.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    c2.borrow_mut().push(a[1]);
                    let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                    ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
                }))
            });
            crate::guest::write_bytes(&mut ctx.memory, STR, b"dlg\0");
            let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
            ctx.memory.write(WCX, wcx);
            assert_ne!(RegisterClassExA(ctx, WCX), 0);
            let dlg = window(ctx, 0x8000_0000, HWND::null());
            let other = window(ctx, 0x8000_0000, HWND::null());

            assert_eq!(SendDlgItemMessageA(ctx, dlg, 100, 0x000d, 0, 0), 0);
            let text = STR + 0x200;
            crate::guest::write_bytes(&mut ctx.memory, text, b"hi\0");
            assert!(!SetDlgItemTextA(ctx, dlg, 100, text));
            assert_eq!(GetDlgItemTextA(ctx, dlg, 100, text, 8), 0);
            assert_eq!(ctx.memory.read::<u8>(text), 0);
            // (Wine: dlls/user32/tests/dialog.c test_GetDlgItemText: a NULL dialog has no
            // items, though top-level windows have id 0.)
            crate::guest::write_bytes(&mut ctx.memory, text, b"Overwrite\0");
            assert_eq!(GetDlgItemTextA(ctx, HWND::null(), 0, text, 8), 0);
            assert_eq!(ctx.memory.read::<u8>(text), 0);

            // WM_SETTEXT through DefDlgProcA is DefWindowProcA's: the title is set.
            let title = STR + 0x300;
            crate::guest::write_bytes(&mut ctx.memory, title, b"Dialog\0");
            assert_eq!(DefDlgProcA(ctx, dlg, 0x000c, 0, title), 1);

            let msg = STR + 0x380;
            ctx.memory
                .write::<[u32; 7]>(msg, [other.to_raw(), 0x0400, 0, 0, 0, 0, 0]);
            assert!(!IsDialogMessageA(ctx, dlg, Ptr::new(msg)));
            calls.borrow_mut().clear();
            ctx.memory
                .write::<[u32; 7]>(msg, [dlg.to_raw(), 0x0400, 0, 0, 0, 0, 0]);
            assert!(IsDialogMessageA(ctx, dlg, Ptr::new(msg)));
            assert!(
                calls.borrow().contains(&0x0400),
                "the message wasn't dispatched"
            );

            // CreateCursor is now backed by real bitmaps in cursoricon.rs (no longer faked).
            assert_ne!(
                CreateCursor(ctx, 0, 0, 0, 32, 32, Ptr::new(0), Ptr::new(0)),
                0
            );
            let faked = crate::faked::snapshot();
            for what in ["IsDialogMessage"] {
                assert!(
                    faked.iter().any(|(_, _, w, _)| w.starts_with(what)),
                    "{what} not logged"
                );
            }
        },
    );
}

/// A window DC's visible area is GetClientRect's (one asked for before the host window exists
/// too): the host window's follows the host size (a
/// DirectDraw display-mode change, resize_host_window), not the size the window was made with;
/// a window with an empty client area clips to NULLREGION (Wine: dlls/win32u/clipping.c
/// NtGdiGetAppClipBox, NtGdiGetRgnBox of the DC's empty visible region).
#[test]
fn window_dc_clip_box() {
    in_own_process(concat!(module_path!(), "::window_dc_clip_box"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
            }))
        });
        crate::guest::write_bytes(&mut ctx.memory, STR, b"clip\0");
        let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
        ctx.memory.write(WCX, wcx);
        assert_ne!(RegisterClassExA(ctx, WCX), 0);
        let out = STR + 0x200;
        // Before the host window (a dialog not making it): the window's DC, its visible
        // area the window's client area (Wine: the DCE's visible region), not the 1x1
        // placeholder bitmap.
        let dialog = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        assert!(!dialog.is_null() && lock().window.is_none());
        // Shown at 64x64, a visible 16x16 child of it, still no host window: the child DC's
        // clip box is its client area (Wine: the visible region, cut by the parent's client
        // area and the screen).
        const SWP_NOZORDER_SHOWWINDOW: u32 = 0x0004 | 0x0040;
        assert!(SetWindowPos(
            ctx,
            dialog,
            0,
            0,
            0,
            64,
            64,
            SWP_NOZORDER_SHOWWINDOW
        ));
        let kid = window(ctx, 0x5000_0000, dialog);
        assert!(lock().window.is_none());
        let early = GetDC(ctx, kid);
        assert_eq!(
            crate::gdi32::GetClipBox(ctx, early, Ptr::new(out)),
            crate::gdi32::SIMPLEREGION
        );
        assert_eq!(ctx.memory.read::<[i32; 4]>(out), [0, 0, 16, 16]);
        ReleaseDC(ctx, kid, early);
        // The dialog's own DC: its client area (GetClientRect's, Wine's window DC clip box).
        let early = GetDC(ctx, dialog);
        assert!(GetClientRect(ctx, dialog, Ptr::new(out + 0x10)));
        let client = ctx.memory.read::<[i32; 4]>(out + 0x10);
        assert!(client[2] > 0 && client[3] > 0, "{client:?}");
        assert_eq!(
            crate::gdi32::GetClipBox(ctx, early, Ptr::new(out)),
            crate::gdi32::SIMPLEREGION
        );
        assert_eq!(ctx.memory.read::<[i32; 4]>(out), client);
        ReleaseDC(ctx, dialog, early);
        let top = window(ctx, 0x9000_0000, HWND::null()); // the host window, 16x16
        let dc = GetDC(ctx, top);
        assert_eq!(
            crate::gdi32::GetClipBox(ctx, dc, Ptr::new(out)),
            crate::gdi32::SIMPLEREGION
        );
        assert_eq!(ctx.memory.read::<[i32; 4]>(out), [0, 0, 16, 16]);
        // A display mode sizes the canvas, not the window: its client area (GetClientRect, the
        // window DC's clip box) stays the window's 16x16, as Windows leaves a window a
        // non-exclusive mode change doesn't move (issue 1337).
        resize_host_window(ctx, 80, 60);
        assert!(GetClientRect(ctx, top, Ptr::new(out + 0x10)));
        assert_eq!(ctx.memory.read::<[i32; 4]>(out + 0x10), [0, 0, 16, 16]);
        assert_eq!(
            crate::gdi32::GetClipBox(ctx, dc, Ptr::new(out)),
            crate::gdi32::SIMPLEREGION
        );
        assert_eq!(ctx.memory.read::<[i32; 4]>(out), [0, 0, 16, 16]);
        assert!(crate::gdi32::PtVisible(ctx, dc, 10, 10));

        let empty = CreateWindowExA(
            ctx,
            0,
            Ptr::new(STR),
            Ptr::new(0),
            0x4000_0000, // WS_CHILD
            0,
            0,
            CW::from_abi(0),
            CW::from_abi(0),
            top,
            0,
            0x40_0000,
            Ptr::new(0),
        );
        assert!(!empty.is_null());
        let edc = GetDC(ctx, empty);
        assert_eq!(
            crate::gdi32::GetClipBox(ctx, edc, Ptr::new(out)),
            crate::gdi32::NULLREGION
        );
        assert_eq!(ctx.memory.read::<[i32; 4]>(out), [0, 0, 0, 0]);
    });
}
