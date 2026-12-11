//! IsDialogMessage's keyboard handling (Wine: dlls/user32/dialog.c IsDialogMessageW).

use std::{cell::Cell, rc::Rc};

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const MSG_AT: u32 = 0x1_0380;
const PEEKED: u32 = 0x1_0800;
const WCX: u32 = 0x1_0900;

const WM_KEYDOWN: u32 = 0x0100;
const WM_CHAR: u32 = 0x0102;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSCHAR: u32 = 0x0106;
const WM_GETDLGCODE: u32 = 0x0087;
const DLGC_WANTALLKEYS: u32 = 0x4;

struct Env {
    ctx: Context,
    /// (message, wParam) of every call of the window procedure.
    calls: Rc<std::cell::RefCell<Vec<(u32, u32)>>>,
    /// What the window procedure answers WM_GETDLGCODE.
    dlg_code: Rc<Cell<u32>>,
    /// (message, wParam, lParam) of every call of the window procedure.
    full: Rc<std::cell::RefCell<Vec<(u32, u32, u32)>>>,
}

fn env() -> Env {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
    let dlg_code = Rc::new(Cell::new(0));
    let full = Rc::new(std::cell::RefCell::new(Vec::new()));
    let (c2, d2, f2) = (calls.clone(), dlg_code.clone(), full.clone());
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            c2.borrow_mut().push((a[1], a[2]));
            f2.borrow_mut().push((a[1], a[2], a[3]));
            if a[1] == WM_GETDLGCODE {
                ctx.cpu.regs.eax = d2.get();
                return;
            }
            let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
            ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
        }))
    });
    crate::guest::write_bytes(&mut ctx.memory, STR, b"win\0");
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(&mut ctx, WCX), 0);
    Env {
        ctx,
        calls,
        dlg_code,
        full,
    }
}

/// A childless top-level window, as StarCraft's main window.
fn window(ctx: &mut Context) -> HWND {
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR),
        Ptr::new(0),
        0x8000_0000,
        0,
        0,
        CW::from_abi(16),
        CW::from_abi(16),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

/// IsDialogMessageA on a key message (`message`, `vk`, scan code `scan`) for `hwnd`.
fn key(ctx: &mut Context, dlg: HWND, hwnd: HWND, message: u32, vk: u32, scan: u32) -> bool {
    ctx.memory.write::<[u32; 7]>(
        MSG_AT,
        [hwnd.to_raw(), message, vk, (scan << 16) | 1, 0, 0, 0],
    );
    IsDialogMessageA(ctx, dlg, Ptr::new(MSG_AT))
}

/// The character message (`message`) posted, if any: (hwnd, wParam).
fn posted(ctx: &mut Context, message: u32) -> Option<(u32, u32)> {
    PeekMessageA(ctx, Ptr::new(PEEKED), HWND::null(), message, message, 1).then(|| {
        let m: [u32; 7] = ctx.memory.read(PEEKED);
        (m[0], m[2])
    })
}

/// A key IsDialogMessageA takes for its dialog is translated, then dispatched: Wine's
/// IsDialogMessageW ends with TranslateMessage + DispatchMessageW, so a game whose loop hands
/// every message to IsDialogMessage (StarCraft) still gets its WM_CHAR (issue 1163), and
/// WM_SYSCHAR for WM_SYSKEYDOWN. WM_GETDLGCODE is asked on each WM_KEYDOWN.
#[test]
fn is_dialog_message_translates_keys() {
    in_own_process(
        concat!(module_path!(), "::is_dialog_message_translates_keys"),
        || {
            let mut e = env();
            let ctx = &mut e.ctx;
            let w = window(ctx);
            e.calls.borrow_mut().clear();

            assert!(key(ctx, w, w, WM_KEYDOWN, 0x41, 0x1e)); // 'A'
            assert!(
                e.calls.borrow().contains(&(WM_GETDLGCODE, 0x41)),
                "WM_GETDLGCODE not asked"
            );
            assert!(
                e.calls.borrow().contains(&(WM_KEYDOWN, 0x41)),
                "the WM_KEYDOWN wasn't dispatched"
            );
            assert_eq!(posted(ctx, WM_CHAR), Some((w.to_raw(), u32::from(b'a'))));

            assert!(key(ctx, w, w, WM_SYSKEYDOWN, 0x41, 0x1e));
            assert_eq!(posted(ctx, WM_SYSCHAR), Some((w.to_raw(), u32::from(b'a'))));
        },
    );
}

/// The navigation keys a window doesn't want (WM_GETDLGCODE 0, DefWindowProc's) are the
/// dialog's: Wine handles Enter, Escape and the arrows before TranslateMessage, so no WM_CHAR
/// 0d/1b (issue 1173). Tab on a window that isn't a dialog and has no tab stop is FALSE (Wine:
/// GetNextDlgTabItem finds nothing), left to the caller. With DLGC_WANTALLKEYS every key is
/// the window's, translated: Enter gives WM_CHAR 0d.
#[test]
fn is_dialog_message_navigation_keys() {
    in_own_process(
        concat!(module_path!(), "::is_dialog_message_navigation_keys"),
        || {
            let mut e = env();
            let ctx = &mut e.ctx;
            let w = window(ctx);

            for (vk, scan) in [(0x0d, 0x1c), (0x1b, 0x01), (0x25, 0x4b)] {
                assert!(key(ctx, w, w, WM_KEYDOWN, vk, scan), "vk {vk:#x}");
                assert_eq!(posted(ctx, WM_CHAR), None, "a WM_CHAR for vk {vk:#x}");
            }

            e.calls.borrow_mut().clear();
            assert!(
                !key(ctx, w, w, WM_KEYDOWN, 0x09, 0x0f),
                "Tab on a non-dialog"
            );
            assert!(
                !e.calls.borrow().contains(&(WM_KEYDOWN, 0x09)),
                "Tab dispatched"
            );
            assert_eq!(posted(ctx, WM_CHAR), None);

            e.dlg_code.set(DLGC_WANTALLKEYS);
            assert!(key(ctx, w, w, WM_KEYDOWN, 0x0d, 0x1c));
            assert_eq!(posted(ctx, WM_CHAR), Some((w.to_raw(), 0x0d)));
            assert!(key(ctx, w, w, WM_KEYDOWN, 0x09, 0x0f));
            assert_eq!(posted(ctx, WM_CHAR), Some((w.to_raw(), 0x09)));
        },
    );
}

/// Tab on a dialog (a "#32770" window) is the dialog's even without a control: TRUE, no
/// WM_CHAR (Wine: WM_NEXTDLGCTL).
#[test]
fn is_dialog_message_tab_on_dialog() {
    in_own_process(
        concat!(module_path!(), "::is_dialog_message_tab_on_dialog"),
        || {
            let mut e = env();
            let ctx = &mut e.ctx;
            let dlg = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
            assert!(!dlg.is_null());
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x09, 0x0f));
            assert_eq!(posted(ctx, WM_CHAR), None);
        },
    );
}

/// A child of `parent` of `style` (WS_CHILD added).
fn child(ctx: &mut Context, parent: HWND, style: u32) -> HWND {
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR),
        Ptr::new(0),
        0x4000_0000 | style,
        0,
        0,
        CW::from_abi(4),
        CW::from_abi(4),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

/// Tab on a window that isn't a dialog follows Wine's GetNextDlgTabItem(hDlg, focus unless it's
/// hDlg, Shift): TRUE (the key the dialog's) for a visible, enabled WS_TABSTOP child; FALSE
/// when only hidden, disabled or non-tab-stop children; TRUE with the focus on another window
/// (DIALOG_GetNextTabItem returns it); FALSE for Shift+Tab with the focus on hDlg.
#[test]
fn is_dialog_message_tab_on_non_dialog() {
    in_own_process(
        concat!(module_path!(), "::is_dialog_message_tab_on_non_dialog"),
        || {
            let mut e = env();
            let ctx = &mut e.ctx;
            const WS_VISIBLE: u32 = 0x1000_0000;
            const WS_DISABLED: u32 = 0x0800_0000;
            const WS_TABSTOP: u32 = 0x0001_0000;
            let tab = |ctx: &mut Context, w: HWND| {
                SetFocus(ctx, w);
                assert_eq!(GetFocus(ctx), w);
                key(ctx, w, w, WM_KEYDOWN, 0x09, 0x0f)
            };

            let with_stop = window(ctx);
            child(ctx, with_stop, WS_VISIBLE | WS_TABSTOP);
            assert!(tab(ctx, with_stop), "a tab stop child");

            let without = window(ctx);
            child(ctx, without, WS_TABSTOP); // hidden
            child(ctx, without, WS_VISIBLE | WS_DISABLED | WS_TABSTOP);
            let plain = child(ctx, without, WS_VISIBLE);
            assert!(!tab(ctx, without), "no usable tab stop");

            // The focus on a child: GetNextDlgTabItem finds it (or the next one).
            SetFocus(ctx, plain);
            assert_eq!(GetFocus(ctx), plain);
            assert!(
                key(ctx, without, without, WM_KEYDOWN, 0x09, 0x0f),
                "focus on a child"
            );

            // Shift+Tab with the focus on hDlg: GetNextDlgTabItem(hDlg, NULL, TRUE) is NULL.
            state()
                .input
                .borrow_mut()
                .retrieved(WM_KEYDOWN, 0x10, 0x002a_0001);
            assert!(GetKeyState(ctx, 0x10) as u16 & 0x8000 != 0);
            assert!(!tab(ctx, with_stop), "Shift+Tab");
        },
    );
}

/// The navigation keys a window doesn't want are the dialog's, neither translated nor
/// dispatched (Wine: IsDialogMessageW): Escape sends WM_COMMAND(IDCANCEL); Enter the
/// DM_GETDEFID id's WM_COMMAND (a dialog's default id; IDOK for a window answering 0), or
/// nothing when that control is disabled; an arrow WM_NEXTDLGCTL(NULL, TRUE); Tab on a dialog
/// WM_NEXTDLGCTL(Shift, FALSE).
#[test]
fn is_dialog_message_navigation_commands() {
    in_own_process(
        concat!(module_path!(), "::is_dialog_message_navigation_commands"),
        || {
            const WM_COMMAND: u32 = 0x0111;
            const WM_NEXTDLGCTL: u32 = 0x0028;
            const DM_GETDEFID: u32 = 0x0400;
            const DM_SETDEFID: u32 = 0x0401;
            let mut e = env();
            let ctx = &mut e.ctx;
            let w = window(ctx);
            let log = e.calls.clone();
            let calls = |_: &()| log.borrow().clone();

            log.borrow_mut().clear();
            assert!(key(ctx, w, w, WM_KEYDOWN, 0x1b, 0x01));
            assert!(calls(&()).contains(&(WM_COMMAND, 2)), "{:x?}", calls(&()));
            assert!(
                !calls(&()).contains(&(WM_KEYDOWN, 0x1b)),
                "Escape dispatched"
            );

            log.borrow_mut().clear();
            assert!(key(ctx, w, w, WM_KEYDOWN, 0x0d, 0x1c));
            assert!(calls(&()).contains(&(DM_GETDEFID, 0)));
            assert!(calls(&()).contains(&(WM_COMMAND, 1)), "{:x?}", calls(&()));
            assert!(
                !calls(&()).contains(&(WM_KEYDOWN, 0x0d)),
                "Enter dispatched"
            );

            let dlg = create_dialog(ctx, 0, CALLBACK_4, 0, false, Some(7));
            log.borrow_mut().clear();
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x0d, 0x1c));
            assert!(calls(&()).contains(&(WM_COMMAND, 7)), "{:x?}", calls(&()));

            log.borrow_mut().clear();
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x28, 0x50));
            assert!(
                calls(&()).contains(&(WM_NEXTDLGCTL, 0)),
                "{:x?}",
                calls(&())
            );
            log.borrow_mut().clear();
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x09, 0x0f));
            assert!(
                calls(&()).contains(&(WM_NEXTDLGCTL, 0)),
                "{:x?}",
                calls(&())
            );

            // The default id's control disabled: Enter sends nothing.
            let ctl = CreateWindowExA(
                ctx,
                0,
                Ptr::new(STR),
                Ptr::new(0),
                0x4800_0000, // WS_CHILD | WS_DISABLED
                0,
                0,
                CW::from_abi(4),
                CW::from_abi(4),
                dlg,
                9,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!ctl.is_null());
            SendMessageA(ctx, dlg, DM_SETDEFID, 9, 0);
            log.borrow_mut().clear();
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x0d, 0x1c));
            assert!(
                !calls(&()).iter().any(|c| c.0 == WM_COMMAND),
                "{:x?}",
                calls(&())
            );
        },
    );
}

/// Shift down (true) or up, as GetKeyState sees it.
fn shift(down: bool) {
    let message = if down { WM_KEYDOWN } else { 0x0101 }; // WM_KEYUP
    state()
        .input
        .borrow_mut()
        .retrieved(message, 0x10, 0x002a_0001);
}

/// The messages' lParams (Wine: IsDialogMessageW): Tab on a dialog is WM_NEXTDLGCTL(Shift's
/// 0x8000 or 0, FALSE), an arrow WM_NEXTDLGCTL(the control, TRUE) (NULL for the dialog
/// itself), Escape WM_COMMAND(IDCANCEL, GetDlgItem(IDCANCEL)), Enter WM_COMMAND(the default
/// id, its control or NULL).
#[test]
fn is_dialog_message_navigation_lparams() {
    in_own_process(
        concat!(module_path!(), "::is_dialog_message_navigation_lparams"),
        || {
            const WM_COMMAND: u32 = 0x0111;
            const WM_NEXTDLGCTL: u32 = 0x0028;
            let mut e = env();
            let ctx = &mut e.ctx;
            let log = e.full.clone();
            let dlg = create_dialog(ctx, 0, CALLBACK_4, 0, false, Some(7));
            let ctl = child(ctx, dlg, 0x1001_0000); // WS_VISIBLE | WS_TABSTOP
            let sent = |m: u32| -> Vec<(u32, u32)> {
                log.borrow()
                    .iter()
                    .filter(|c| c.0 == m)
                    .map(|c| (c.1, c.2))
                    .collect()
            };

            log.borrow_mut().clear();
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x09, 0x0f));
            shift(true);
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x09, 0x0f));
            shift(false);
            assert_eq!(sent(WM_NEXTDLGCTL), [(0, 0), (0x8000, 0)]);

            log.borrow_mut().clear();
            assert!(key(ctx, dlg, ctl, WM_KEYDOWN, 0x28, 0x50));
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x26, 0x48));
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x25, 0x4b));
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x27, 0x4d));
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x28, 0x50));
            // (An arrow: the control the key was for; from the dialog itself, Left/Up NULL and
            // Right/Down its first visible, enabled child: GetNextDlgGroupItem(hDlg, hDlg).)
            let c = ctl.to_raw();
            assert_eq!(
                sent(WM_NEXTDLGCTL),
                [(c, 1), (0, 1), (0, 1), (c, 1), (c, 1)]
            );

            log.borrow_mut().clear();
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x1b, 0x01));
            assert!(key(ctx, dlg, dlg, WM_KEYDOWN, 0x0d, 0x1c));
            assert_eq!(sent(WM_COMMAND), [(2, 0), (7, 0)]);
        },
    );
}

/// Tab on a window that isn't a dialog walks its tab stops as Wine's DIALOG_GetNextTabItem:
/// from A to the next one, B; from the last, around to the first; Shift+Tab backwards,
/// wrapping; from a focus outside the window, the first tab stop.
#[test]
fn is_dialog_message_tab_walk() {
    in_own_process(
        concat!(module_path!(), "::is_dialog_message_tab_walk"),
        || {
            let mut e = env();
            let ctx = &mut e.ctx;
            let w = window(ctx);
            let a = child(ctx, w, 0x1001_0000);
            child(ctx, w, 0x1000_0000); // not a tab stop
            let b = child(ctx, w, 0x1001_0000);
            let other = window(ctx);
            let tab = |ctx: &mut Context| key(ctx, w, w, WM_KEYDOWN, 0x09, 0x0f);

            SetFocus(ctx, a);
            assert!(tab(ctx));
            assert_eq!(GetFocus(ctx), b, "A to B");
            assert!(tab(ctx));
            assert_eq!(GetFocus(ctx), a, "B around to A");
            shift(true);
            assert!(tab(ctx));
            assert_eq!(GetFocus(ctx), b, "Shift: A back around to B");
            shift(false);
            SetFocus(ctx, other);
            assert!(tab(ctx));
            assert_eq!(GetFocus(ctx), a, "from outside: the first");

            // The focus on a grandchild (an edit in a panel): from the child holding it, so Tab
            // goes on to the next tab stop, not back to the first (Wine: DIALOG_GetNextTabItem
            // continues after GetParent(focus)).
            let panel = child(ctx, w, 0x1000_0000); // visible, not a tab stop
            let c = child(ctx, w, 0x1001_0000);
            let inner = child(ctx, panel, 0x1001_0000);
            SetFocus(ctx, inner);
            assert!(tab(ctx));
            assert_eq!(GetFocus(ctx), c, "from inside the panel to the next");
        },
    );
}
