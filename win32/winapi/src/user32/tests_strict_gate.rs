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

            assert!(EnumWindows(ctx, CALLBACK_2, 1));
            let tops = seen.borrow().clone();
            assert!(tops.contains(&a.to_raw()) && tops.contains(&b.to_raw()));
            assert!(!tops.contains(&kid.to_raw()), "a child isn't top-level");
            seen.borrow_mut().clear();
            assert!(!EnumWindows(ctx, CALLBACK_2, 0), "the callback's FALSE");
            assert_eq!(seen.borrow().len(), 1);
            // A NULL callback: FALSE, logged, not a host panic (Windows faults calling it).
            assert!(!EnumWindows(ctx, 0, 1));
            assert!(!EnumChildWindows(ctx, a, 0, 1));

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

/// The dialog item functions find no control (dialogs here have none; Wine's would forward to
/// GetDlgItem's control and fail the same way without one: SendDlgItemMessageA 0,
/// SetDlgItemTextA FALSE, GetDlgItemTextA 0 with an empty string); DefDlgProcA does
/// DefWindowProcA's part; IsDialogMessageA is FALSE for a message not for the dialog and TRUE,
/// dispatched, for one that is (Wine: dlls/user32/dialog.c IsDialogMessageW); CreateCursor
/// gives a handle that isn't NULL. Each logged with faked!.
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

            // WM_SETTEXT through DefDlgProcA is DefWindowProcA's: the title is set.
            let title = STR + 0x300;
            crate::guest::write_bytes(&mut ctx.memory, title, b"Dialog\0");
            assert_eq!(DefDlgProcA(ctx, dlg, 0x000c, 0, title), 1);
            // WM_CLOSE the dialog procedure didn't handle: WM_COMMAND(IDCANCEL) posted (Wine:
            // defdlg.c DEFDLG_Proc), 0 returned.
            assert_eq!(DefDlgProcA(ctx, dlg, 0x0010, 0, 0), 0);
            let got = STR + 0x3c0;
            let mut cancel = false;
            while PeekMessageA(ctx, Ptr::new(got), HWND::null(), 0, 0, 1) {
                cancel |= ctx.memory.read::<[u32; 3]>(got) == [dlg.to_raw(), 0x0111, 2];
            }
            assert!(cancel, "no WM_COMMAND(IDCANCEL)");
            DefDlgProcA(ctx, dlg, 0x0014, 0, 0); // WM_ERASEBKGND: DEFDLG_Proc's, faked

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
            // A key the dialog gets is translated first (Wine: IsDialogMessageW's
            // TranslateMessage): its WM_CHAR is posted.
            ctx.memory
                .write::<[u32; 7]>(msg, [dlg.to_raw(), 0x0100, 0x41, 0x001e_0001, 0, 0, 0]);
            assert!(IsDialogMessageA(ctx, dlg, Ptr::new(msg)));
            let mut chr = false;
            while PeekMessageA(ctx, Ptr::new(got), HWND::null(), 0, 0, 1) {
                chr |= ctx.memory.read::<[u32; 2]>(got) == [dlg.to_raw(), 0x0102];
            }
            assert!(chr, "no WM_CHAR from IsDialogMessage");
            // Tab to a window that isn't a dialog isn't IsDialogMessage's (Wine: no next tab
            // item, FALSE): the caller keeps it.
            ctx.memory
                .write::<[u32; 7]>(msg, [dlg.to_raw(), 0x0100, 0x09, 0x000f_0001, 0, 0, 0]);
            assert!(!IsDialogMessageA(ctx, dlg, Ptr::new(msg)));

            assert_ne!(
                CreateCursor(ctx, 0, 0, 0, 32, 32, Ptr::new(0), Ptr::new(0)),
                0
            );
            let faked = crate::faked::snapshot();
            for what in [
                "dialog item functions",
                "DefDlgProcA",
                "IsDialogMessage",
                "CreateCursor",
            ] {
                assert!(
                    faked.iter().any(|(_, _, w, _)| w.starts_with(what)),
                    "{what} not logged"
                );
            }
        },
    );
}

/// A window DC's visible area is GetClientRect's (one asked for before the host window exists:
/// the screen's): the host window's follows the host size (a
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
        // Before the host window: a display DC, the screen visible (not a 1x1 bitmap).
        // (A window's DC before the host window exists, a dialog not making it: a display
        // DC.)
        let dialog = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        assert!(!dialog.is_null() && state().window.borrow().is_none());
        let early = GetDC(ctx, dialog);
        assert_eq!(
            crate::gdi32::GetClipBox(ctx, early, Ptr::new(out)),
            crate::gdi32::SIMPLEREGION
        );
        let (sw, sh) = screen();
        assert_eq!(
            ctx.memory.read::<[i32; 4]>(out),
            [0, 0, sw as i32, sh as i32]
        );
        let top = window(ctx, 0x9000_0000, HWND::null()); // the host window, 16x16
        let dc = GetDC(ctx, top);
        assert_eq!(
            crate::gdi32::GetClipBox(ctx, dc, Ptr::new(out)),
            crate::gdi32::SIMPLEREGION
        );
        assert_eq!(ctx.memory.read::<[i32; 4]>(out), [0, 0, 16, 16]);
        resize_host_window(ctx, 80, 60);
        assert!(GetClientRect(ctx, top, Ptr::new(out + 0x10)));
        assert_eq!(ctx.memory.read::<[i32; 4]>(out + 0x10), [0, 0, 80, 60]);
        assert_eq!(
            crate::gdi32::GetClipBox(ctx, dc, Ptr::new(out)),
            crate::gdi32::SIMPLEREGION
        );
        assert_eq!(ctx.memory.read::<[i32; 4]>(out), [0, 0, 80, 60]);
        assert!(crate::gdi32::PtVisible(ctx, dc, 70, 50));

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

/// CreateDialogParam's dialog as Windows makes it (Wine: dlls/user32/dialog.c
/// DIALOG_CreateIndirect, defdlg.c USER_DefDlgProcA): the dialog procedure at DWLP_DLGPROC,
/// called through DefDlgProcA (WM_INITDIALOG, the procedure's DWLP_MSGRESULT for WM_COMMAND, its
/// result for WM_CTLCOLORDLG), an unhandled WM_CLOSE becoming WM_COMMAND(IDCANCEL); a
/// DWLP_DLGPROC that isn't code isn't called. IsDialogMessage
/// keeps the navigation keys from TranslateMessage (Wine: IsDialogMessageW): Enter sends IDOK,
/// Escape IDCANCEL, Tab WM_NEXTDLGCTL, none posting a WM_CHAR, unless the window's
/// WM_GETDLGCODE wants every message.
#[test]
fn dialog_procedure_and_keys() {
    in_own_process(
        concat!(module_path!(), "::dialog_procedure_and_keys"),
        || {
            const DWLP_MSGRESULT: i32 = 0;
            const DWLP_DLGPROC: i32 = 4;
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(u32, u32)>::new()));
            let want = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let (s, wnt) = (seen.clone(), want.clone());
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
                    assert_eq!(addr, CALLBACK_4);
                    s.borrow_mut().push((a[1], a[2]));
                    let h = HWND::from_raw(a[0]);
                    ctx.cpu.regs.eax = match a[1] {
                        0x0087 => {
                            // WM_GETDLGCODE: a dialog procedure answers through DWLP_MSGRESULT.
                            SetWindowLongA(ctx, h, DWLP_MSGRESULT, wnt.get());
                            1
                        }
                        0x0111 => {
                            SetWindowLongA(ctx, h, DWLP_MSGRESULT, 0x55);
                            1
                        }
                        0x0136 => 0x77, // WM_CTLCOLORDLG: a brush, returned as is
                        _ => 0,
                    };
                }))
            });
            let dlg = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0x1234);
            assert!(!dlg.is_null());
            assert_eq!(GetWindowLongA(ctx, dlg, DWLP_DLGPROC), CALLBACK_4);
            assert!(seen.borrow().contains(&(0x0110, 0)), "no WM_INITDIALOG");
            // The window procedure is DefDlgProcA's (never 0): a subclass that chains through
            // CallWindowProc with the old procedure reaches the dialog procedure.
            const GWL_WNDPROC: i32 = -4;
            let old = SetWindowLongA(ctx, dlg, GWL_WNDPROC, CALLBACK_4);
            assert_eq!(old, DEF_DLG_PROC);
            assert_eq!(CallWindowProcA(ctx, old, dlg, 0x0111, 7, 0), 0x55);
            assert_eq!(SetWindowLongA(ctx, dlg, GWL_WNDPROC, old), CALLBACK_4);
            // DM_SETDEFID's id is DM_GETDEFID's (MAKELONG(id, DC_HASDEFID)); Enter sends it.
            assert_eq!(SendMessageA(ctx, dlg, 0x0401, 9, 0), 1);
            assert_eq!(SendMessageA(ctx, dlg, 0x0400, 0, 0), 0x534b_0009);

            assert_eq!(SendMessageA(ctx, dlg, 0x0111, 7, 0), 0x55, "DWLP_MSGRESULT");
            assert_eq!(
                SendMessageA(ctx, dlg, 0x0136, 0, 0),
                0x77,
                "the procedure's result"
            );
            assert_eq!(SendMessageA(ctx, dlg, 0x0010, 0, 0), 0);
            let got = STR + 0x3c0;
            let mut cancel = false;
            while PeekMessageA(ctx, Ptr::new(got), HWND::null(), 0, 0, 1) {
                cancel |= ctx.memory.read::<[u32; 3]>(got) == [dlg.to_raw(), 0x0111, 2];
            }
            assert!(cancel, "WM_CLOSE: no WM_COMMAND(IDCANCEL)");

            // Navigation keys: the dialog's, never translated.
            let msg = STR + 0x380;
            let key = |ctx: &mut Context, vk: u32| {
                ctx.memory
                    .write::<[u32; 7]>(msg, [dlg.to_raw(), 0x0100, vk, 0x0001_0001, 0, 0, 0]);
                assert!(IsDialogMessageA(ctx, dlg, Ptr::new(msg)));
                let mut chars = Vec::new();
                while PeekMessageA(ctx, Ptr::new(got), HWND::null(), 0, 0, 1) {
                    let [h, m, w] = ctx.memory.read::<[u32; 3]>(got);
                    if h == dlg.to_raw() && m == 0x0102 {
                        chars.push(w);
                    }
                }
                chars
            };
            for (vk, sent) in [
                (0x0d, (0x0111, 9)),
                (0x1b, (0x0111, 2)),
                (0x09, (0x0028, 0)),
            ] {
                seen.borrow_mut().clear();
                assert_eq!(key(ctx, vk), Vec::<u32>::new(), "key {vk:#x}: a WM_CHAR");
                assert!(
                    seen.borrow().contains(&sent),
                    "key {vk:#x}: {sent:x?} not sent"
                );
                assert!(
                    !seen.borrow().contains(&(0x0100, vk)),
                    "key {vk:#x}: dispatched"
                );
            }
            // A window that wants every message (DLGC_WANTMESSAGE) gets Enter translated.
            want.set(0x4);
            seen.borrow_mut().clear();
            assert_eq!(key(ctx, 0x0d), vec![0x0d]);
            assert!(seen.borrow().contains(&(0x0100, 0x0d)), "not dispatched");

            // DWLP_DLGPROC not code: not called, logged; 0 for WM_COMMAND (DWLP_MSGRESULT cleared).
            SetWindowLongA(ctx, dlg, DWLP_DLGPROC, 0x00de_ad00);
            assert_eq!(DefDlgProcA(ctx, dlg, 0x0111, 7, 0), 0);
        },
    );
}
