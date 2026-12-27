//! Dialogs on Wine's model (dlls/user32/dialog.c DIALOG_CreateIndirect, defdlg.c DefDlgProcA/W):
//! the "#32770" class's window procedure is DefDlgProc, the dialog procedure is at
//! DWLP_DLGPROC, DefDlgProc calls it and returns DWLP_MSGRESULT, DM_GETDEFID/DM_SETDEFID keep
//! the default id. Expected values from Wine's code and its tests (dlls/user32/tests/dialog.c
//! test_DialogBoxParam/test_GetDlgItem's DWLP_DLGPROC, test_SaveRestoreFocus's DM_GETDEFID).

use std::{cell::RefCell, rc::Rc};

use runtime::{ContFn, Context};

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const PEEKED: u32 = 0x1_0800;

const GWL_WNDPROC: i32 = -4;
const GCL_WNDPROC: i32 = -24;
const DWLP_MSGRESULT: i32 = 0;
const DWLP_DLGPROC: i32 = 4;
const WM_SETTEXT: u32 = 0x000c;
const WM_CLOSE: u32 = 0x0010;
const WM_INITDIALOG: u32 = 0x0110;
const WM_COMMAND: u32 = 0x0111;
const DM_GETDEFID: u32 = 0x0400;
const DM_SETDEFID: u32 = 0x0401;
const MY_MSG: u32 = 0x0410;
const DC_HASDEFID: u32 = 0x534b;
const IDOK: u32 = 1;
const IDCANCEL: u32 = 2;
/// Where the "program's" DefDlgProcA import is, in tests that give it one.
const IMPORTED: u32 = 0x50_0000;

struct Env {
    ctx: Context,
    /// (hwnd, message, wParam, lParam) of every call of the dialog procedure.
    calls: Rc<RefCell<Vec<[u32; 4]>>>,
    /// The id the dialog procedure sets with DM_SETDEFID at WM_INITDIALOG.
    set_def: Rc<RefCell<Option<u32>>>,
}

/// A dialog procedure (CALLBACK_4): WM_INITDIALOG TRUE (after DM_SETDEFID when asked), MY_MSG
/// handled with DWLP_MSGRESULT 42, anything else FALSE (DefWindowProcA's for a window that
/// isn't a dialog).
fn env() -> Env {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let set_def = Rc::new(RefCell::new(None));
    let (c2, s2) = (calls.clone(), set_def.clone());
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            c2.borrow_mut().push([a[0], a[1], a[2], a[3]]);
            let hwnd = HWND::from_raw(a[0]);
            ctx.cpu.regs.eax = match a[1] {
                WM_INITDIALOG => {
                    if let Some(id) = *s2.borrow() {
                        // (The nested call of this procedure doesn't run it: eax 0 is its
                        // answer, so DefDlgProc handles DM_SETDEFID.)
                        ctx.cpu.regs.eax = 0;
                        SendMessageA(ctx, hwnd, DM_SETDEFID, id, 0);
                    }
                    1
                }
                MY_MSG => {
                    SetWindowLongA(ctx, hwnd, DWLP_MSGRESULT, 42);
                    1
                }
                // (As a plain window's procedure, def_dlg_proc_without_extra_bytes: DefWindowProcA.)
                m if !super::dialog::has_info(a[0]) => {
                    let m = <Result<WM, u32> as FromABIParam>::from_abi(m);
                    DefWindowProcA(ctx, hwnd, m, a[2], a[3])
                }
                _ => 0,
            };
        }))
    });
    Env {
        ctx,
        calls,
        set_def,
    }
}

/// The context's block table with the reserved builtins and, when `import`, the program's own
/// DefDlgProcA at IMPORTED (as a program importing it has).
fn with_blocks(ctx: &mut Context, import: bool) {
    let mut t = ctx.blocks.iter().collect::<Vec<_>>();
    if import {
        t.push((IMPORTED, DefDlgProcA_stdcall as ContFn));
    }
    ctx.blocks = crate::reserved::with_reserved(t);
}

fn posted(ctx: &mut Context, message: u32) -> Option<[u32; 3]> {
    PeekMessageA(ctx, Ptr::new(PEEKED), HWND::null(), message, message, 1).then(|| {
        let m: [u32; 7] = ctx.memory.read(PEEKED);
        [m[0], m[2], m[3]]
    })
}

/// CreateDialogParamA: the window procedure is the class's DefDlgProcA (its reserved address
/// for a program that doesn't import it), the dialog procedure is at DWLP_DLGPROC and gets
/// WM_INITDIALOG with the init param; DefDlgProc returns DWLP_MSGRESULT for a message the
/// procedure handled, and turns an unhandled WM_CLOSE into WM_COMMAND(IDCANCEL).
#[test]
fn dialog_procedure_through_def_dlg_proc() {
    in_own_process(
        concat!(module_path!(), "::dialog_procedure_through_def_dlg_proc"),
        || {
            let mut e = env();
            let ctx = &mut e.ctx;
            with_blocks(ctx, false);
            let dlg = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0x1234);
            assert!(!dlg.is_null());
            let h = dlg.to_raw();
            assert_eq!(GetWindowLongA(ctx, dlg, GWL_WNDPROC), DEF_DLG_PROC_A);
            assert_eq!(GetWindowLongA(ctx, dlg, DWLP_DLGPROC), CALLBACK_4);
            assert!(!IsWindowUnicode(ctx, dlg));
            assert!(
                e.calls.borrow().contains(&[h, WM_INITDIALOG, 0, 0x1234]),
                "no WM_INITDIALOG: {:x?}",
                e.calls.borrow()
            );

            assert_eq!(SendMessageA(ctx, dlg, MY_MSG, 0, 0), 42);
            assert_eq!(SendMessageA(ctx, dlg, WM_CLOSE, 0, 0), 0);
            assert_eq!(posted(ctx, WM_COMMAND), Some([h, IDCANCEL, 0]));
            // A guest call of the reserved address reaches DefDlgProcA.
            e.calls.borrow_mut().clear();
            let f = ctx.indirect32(DEF_DLG_PROC_A);
            assert_eq!(ctx.call_guest(f, &[h, MY_MSG, 0, 0]), 42);
            assert!(e.calls.borrow().iter().any(|c| c[1] == MY_MSG));

            DestroyWindow(ctx, dlg);
        },
    );
}

/// DM_GETDEFID: MAKELONG(id, DC_HASDEFID); a dialog without a default button has IDOK (Wine:
/// DIALOG_get_info). The template's default id is recorded before WM_INITDIALOG, so the
/// procedure's DM_SETDEFID there wins; DM_SETDEFID(0) clears it (DM_GETDEFID 0: no default
/// button to find).
#[test]
fn default_id() {
    in_own_process(concat!(module_path!(), "::default_id"), || {
        let mut e = env();
        let ctx = &mut e.ctx;
        with_blocks(ctx, false);
        let plain = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        assert_eq!(
            SendMessageA(ctx, plain, DM_GETDEFID, 0, 0),
            DC_HASDEFID << 16 | IDOK
        );

        let templ = create_dialog(ctx, 0, CALLBACK_4, 0, false, Some(7));
        assert_eq!(
            SendMessageA(ctx, templ, DM_GETDEFID, 0, 0),
            DC_HASDEFID << 16 | 7
        );

        *e.set_def.borrow_mut() = Some(5);
        let set = create_dialog(ctx, 0, CALLBACK_4, 0, false, Some(7));
        assert_eq!(
            SendMessageA(ctx, set, DM_GETDEFID, 0, 0),
            DC_HASDEFID << 16 | 5
        );
        assert_eq!(SendMessageA(ctx, set, DM_SETDEFID, 0, 0), 1);
        assert_eq!(SendMessageA(ctx, set, DM_GETDEFID, 0, 0), 0);
    });
}

/// SetClassLong(GCL_WNDPROC) on "#32770" is what the next dialog's window procedure is (the
/// class's, as CreateWindowEx takes it).
#[test]
fn dialog_class_procedure_can_be_replaced() {
    in_own_process(
        concat!(module_path!(), "::dialog_class_procedure_can_be_replaced"),
        || {
            let mut e = env();
            let ctx = &mut e.ctx;
            with_blocks(ctx, false);
            let first = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
            assert_eq!(
                SetClassLongA(ctx, first, GCL_WNDPROC, CALLBACK_4),
                DEF_DLG_PROC_A
            );
            let second = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
            assert_eq!(GetWindowLongA(ctx, second, GWL_WNDPROC), CALLBACK_4);
        },
    );
}

/// A program importing DefDlgProcA gets its own address back as the dialog's window procedure;
/// DWLP_DLGPROC naming DefDlgProcA (at its reserved address or the program's) isn't called
/// again without end.
#[test]
fn imported_def_dlg_proc() {
    in_own_process(concat!(module_path!(), "::imported_def_dlg_proc"), || {
        let mut e = env();
        let ctx = &mut e.ctx;
        with_blocks(ctx, true);
        let dlg = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        assert_eq!(GetWindowLongA(ctx, dlg, GWL_WNDPROC), IMPORTED);
        assert_eq!(SendMessageA(ctx, dlg, MY_MSG, 0, 0), 42);
        for wndproc in [DEF_DLG_PROC_A, IMPORTED] {
            SetWindowLongA(ctx, dlg, DWLP_DLGPROC, wndproc);
            assert_eq!(SendMessageA(ctx, dlg, MY_MSG, 0, 0), 0, "{wndproc:#x}");
        }
    });
}

/// A W dialog's window procedure is DefDlgProcW (Unicode). CallWindowProcW of a raw address
/// runs that address's kind (Wine: get_winproc_params finds no winproc for it, no conversion):
/// DefDlgProcA on wide "Hi" sets "H", DefDlgProcW "Hi".
#[test]
fn wide_dialogs() {
    in_own_process(concat!(module_path!(), "::wide_dialogs"), || {
        let mut e = env();
        let ctx = &mut e.ctx;
        with_blocks(ctx, false);
        let w = CreateDialogParamW(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        assert_eq!(GetWindowLongW(ctx, w, GWL_WNDPROC), DEF_DLG_PROC_W);
        assert!(IsWindowUnicode(ctx, w));

        let a = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        let wide: Vec<u8> = "Hi\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        crate::guest::write_bytes(&mut ctx.memory, STR, &wide);
        let out = STR + 0x100;
        for (wndproc, title) in [
            (DEF_DLG_PROC_A, &b"H\0"[..]),
            (DEF_DLG_PROC_W, &b"Hi\0"[..]),
        ] {
            assert_eq!(CallWindowProcW(ctx, wndproc, a, WM_SETTEXT, 0, STR), 1);
            let n = GetWindowTextA(ctx, a, out, 16) as usize;
            assert_eq!(n + 1, title.len(), "{wndproc:#x}");
            assert_eq!(
                ctx.memory.read::<[u8; 3]>(out)[..title.len()],
                *title,
                "{wndproc:#x}"
            );
        }
    });
}

/// A W superclass of "#32770" (GetClassInfoExW's procedure is the A address here) runs
/// DefDlgProc as W: the window's kind picks the procedure, as a builtin winproc's both do in
/// Wine; SendMessageW(WM_SETTEXT, "Hi") sets "Hi". SetClassLongW(GCL_WNDPROC) makes the class
/// W (Wine: alloc_winproc(newval, ansi)): the next W dialog is Unicode; the class's builtin
/// DefDlgProc of either kind gives each dialog its own kind.
#[test]
fn dialog_procedure_kinds() {
    in_own_process(concat!(module_path!(), "::dialog_procedure_kinds"), || {
        const WCX: u32 = STR + 0x40;
        let mut e = env();
        let ctx = &mut e.ctx;
        with_blocks(ctx, false);
        let name: Vec<u8> = "MyDlg\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        crate::guest::write_bytes(&mut ctx.memory, STR, &name);
        // WNDCLASSEXW: cbWndExtra DLGWINDOWEXTRA, lpfnWndProc DefDlgProcA's address.
        let wcx: [u32; 12] = [48, 0, DEF_DLG_PROC_A, 0, 30, 0x40_0000, 0, 0, 6, 0, STR, 0];
        ctx.memory.write(WCX, wcx);
        assert_ne!(RegisterClassExW(ctx, WCX), 0);
        let sup = CreateWindowExW(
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
        assert!(!sup.is_null() && IsWindowUnicode(ctx, sup));
        let text = STR + 0x80;
        let wide: Vec<u8> = "Hi\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        crate::guest::write_bytes(&mut ctx.memory, text, &wide);
        assert_eq!(SendMessageW(ctx, sup, WM_SETTEXT, 0, text), 1);
        let out = STR + 0x100;
        assert_eq!(GetWindowTextA(ctx, sup, out, 16), 2);
        assert_eq!(ctx.memory.read::<[u8; 3]>(out), *b"Hi\0");

        let first = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        SetClassLongW(ctx, first, GCL_WNDPROC, DEF_DLG_PROC_W);
        let a = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        assert_eq!(GetWindowLongA(ctx, a, GWL_WNDPROC), DEF_DLG_PROC_A);
        assert!(!IsWindowUnicode(ctx, a));
        SetClassLongW(ctx, first, GCL_WNDPROC, CALLBACK_4);
        let w = CreateDialogParamW(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        assert_eq!(GetWindowLongW(ctx, w, GWL_WNDPROC), CALLBACK_4);
        assert!(IsWindowUnicode(ctx, w));
    });
}

/// DefDlgProcA on a window without DLGWINDOWEXTRA bytes: the procedure slots read as 0 (no
/// procedure), DefWindowProcA's answer; the window becomes a dialog (Wine: DIALOG_get_info),
/// and DestroyWindow forgets that.
#[test]
fn def_dlg_proc_without_extra_bytes() {
    in_own_process(
        concat!(module_path!(), "::def_dlg_proc_without_extra_bytes"),
        || {
            let mut e = env();
            let ctx = &mut e.ctx;
            with_blocks(ctx, false);
            crate::guest::write_bytes(&mut ctx.memory, STR, b"plain\0");
            let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
            ctx.memory.write(STR + 0x40, wcx);
            assert_ne!(RegisterClassExA(ctx, STR + 0x40), 0);
            let w = CreateWindowExA(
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
            assert!(!super::dialog::has_info(w.to_raw()));
            crate::guest::write_bytes(&mut ctx.memory, STR + 0x80, b"t\0");
            assert_eq!(DefDlgProcA(ctx, w, WM_SETTEXT, 0, STR + 0x80), 1);
            assert!(super::dialog::has_info(w.to_raw()));
            assert!(DestroyWindow(ctx, w));
            assert!(!super::dialog::has_info(w.to_raw()));
        },
    );
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The window's text, read as ANSI (DefWindowProcA's WM_GETTEXT: not through the window's
/// procedure, which may be a test callback).
fn title(ctx: &mut Context, h: HWND) -> Vec<u8> {
    const OUT: u32 = STR + 0x600;
    let get = <Result<WM, u32> as FromABIParam>::from_abi(0x000d);
    let n = DefWindowProcA(ctx, h, get, 64, OUT);
    (0..n).map(|i| ctx.memory.read::<u8>(OUT + i)).collect()
}

fn create(ctx: &mut Context, class: u32, wide: bool) -> HWND {
    let args = (
        0,
        class,
        0,
        0x00cf_0000, // WS_OVERLAPPEDWINDOW
        0,
        0,
        CW::from_abi(16),
        CW::from_abi(16),
        HWND::null(),
        0,
        0x40_0000,
    );
    let h = if wide {
        CreateWindowExW(
            ctx,
            args.0,
            Ptr::new(args.1),
            Ptr::new(args.2),
            args.3,
            args.4,
            args.5,
            args.6,
            args.7,
            args.8,
            args.9,
            args.10,
            Ptr::new(0),
        )
    } else {
        CreateWindowExA(
            ctx,
            args.0,
            Ptr::new(args.1),
            Ptr::new(args.2),
            args.3,
            args.4,
            args.5,
            args.6,
            args.7,
            args.8,
            args.9,
            args.10,
            Ptr::new(0),
        )
    };
    assert!(!h.is_null());
    h
}

/// Expected values from Wine's test (dlls/user32/tests/class.c test_builtinproc, the "#32770"
/// row):
/// GetWindowLongPtrA and W give the A and W procedures (not handles), and CallWindowProcA/W
/// of each runs that procedure's kind: WM_GETTEXT through procA gives ANSI text, through procW
/// wide text, whichever CallWindowProc was used.
#[test]
fn builtin_dialog_procedures_by_kind() {
    in_own_process(
        concat!(module_path!(), "::builtin_dialog_procedures_by_kind"),
        || {
            const CLASS: u32 = STR + 0x40;
            const BUF: u32 = STR + 0x200;
            let mut e = env();
            let ctx = &mut e.ctx;
            with_blocks(ctx, false);
            crate::guest::write_bytes(&mut ctx.memory, CLASS, b"#32770\0");
            let h = create(ctx, CLASS, false);
            crate::guest::write_bytes(&mut ctx.memory, STR, b"deftest\0");
            assert!(SetWindowTextA(ctx, h, Ptr::new(STR)));
            let proc_a = GetWindowLongA(ctx, h, GWL_WNDPROC);
            let proc_w = GetWindowLongW(ctx, h, GWL_WNDPROC);
            assert_eq!((proc_a, proc_w), (DEF_DLG_PROC_A, DEF_DLG_PROC_W));
            const WM_GETTEXT: u32 = 0x000d;
            let ansi = b"deftest\0".to_vec();
            let wide_text = wide("deftest");
            for (call_w, wndproc, expect) in [
                (false, proc_a, &ansi),
                (false, proc_w, &wide_text),
                (true, proc_a, &ansi),
                (true, proc_w, &wide_text),
            ] {
                crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xcc; 32]);
                if call_w {
                    CallWindowProcW(ctx, wndproc, h, WM_GETTEXT, 120, BUF);
                } else {
                    CallWindowProcA(ctx, wndproc, h, WM_GETTEXT, 120, BUF);
                }
                let got: Vec<u8> = (0..expect.len() as u32)
                    .map(|i| ctx.memory.read::<u8>(BUF + i))
                    .collect();
                assert_eq!(
                    &got,
                    expect,
                    "CallWindowProc{} {wndproc:#x}",
                    if call_w { "W" } else { "A" }
                );
            }
        },
    );
}

/// A procedure handed out is the caller's kind, so saving and calling it back works either way
/// (expected values derived from Wine's source, dlls/win32u/class.c get_winproc(proc, ansi),
/// find_winproc, get_winproc_params; test_builtinproc's rows are in
/// builtin_dialog_procedures_by_kind): GetClassInfoExW("#32770")'s lpfnWndProc through
/// CallWindowProcW takes wide text; SetWindowLongA's old value on a W dialog through
/// CallWindowProcA takes ANSI text. CreateWindowEx of a class with the builtin DefDlgProc makes
/// a window of the call's kind, whatever the class's procedure was set with; SendMessageA/W
/// runs it as the message's kind.
#[test]
fn dialog_procedures_handed_out_and_called_back() {
    in_own_process(
        concat!(
            module_path!(),
            "::dialog_procedures_handed_out_and_called_back"
        ),
        || {
            const CLASS: u32 = STR + 0x40;
            const CLASS_W: u32 = STR + 0x80;
            const WCX: u32 = STR + 0x100;
            const TEXT: u32 = STR + 0x300;
            let mut e = env();
            let ctx = &mut e.ctx;
            with_blocks(ctx, false);
            crate::guest::write_bytes(&mut ctx.memory, CLASS, b"#32770\0");
            crate::guest::write_bytes(&mut ctx.memory, CLASS_W, &wide("#32770"));

            assert_ne!(GetClassInfoExW(ctx, 0, CLASS_W, WCX), 0);
            let saved = ctx.memory.read::<u32>(WCX + 8);
            assert_eq!(saved, DEF_DLG_PROC_W);
            let a = create(ctx, CLASS, false);
            crate::guest::write_bytes(&mut ctx.memory, TEXT, &wide("Hello"));
            assert_eq!(CallWindowProcW(ctx, saved, a, WM_SETTEXT, 0, TEXT), 1);
            assert_eq!(title(ctx, a), b"Hello");

            let w = CreateDialogParamW(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
            let old = SetWindowLongA(ctx, w, GWL_WNDPROC, CALLBACK_4);
            assert_eq!(old, DEF_DLG_PROC_A);
            crate::guest::write_bytes(&mut ctx.memory, TEXT, b"Hey\0");
            assert_eq!(CallWindowProcA(ctx, old, w, WM_SETTEXT, 0, TEXT), 1);
            assert_eq!(title(ctx, w), b"Hey");

            SetClassLongW(ctx, a, GCL_WNDPROC, DEF_DLG_PROC_W);
            let ca = create(ctx, CLASS, false);
            assert!(!IsWindowUnicode(ctx, ca));
            assert_eq!(GetWindowLongA(ctx, ca, GWL_WNDPROC), DEF_DLG_PROC_A);
            let cw = create(ctx, CLASS_W, true);
            assert!(IsWindowUnicode(ctx, cw));

            // SendMessageA to a W dialog, SendMessageW to an A one: the message's kind.
            let wd = CreateDialogParamW(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
            crate::guest::write_bytes(&mut ctx.memory, TEXT, b"Hi\0");
            assert_eq!(SendMessageA(ctx, wd, WM_SETTEXT, 0, TEXT), 1);
            assert_eq!(title(ctx, wd), b"Hi");
            let ad = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
            crate::guest::write_bytes(&mut ctx.memory, TEXT, &wide("Yo"));
            assert_eq!(SendMessageW(ctx, ad, WM_SETTEXT, 0, TEXT), 1);
            assert_eq!(title(ctx, ad), b"Yo");
        },
    );
}

/// A TIMERPROC that DispatchMessageW runs isn't a W message to every window it then touches:
/// its SetWindowTextA on an A dialog sets ANSI text (the message kind is the window
/// procedure's only; Wine: dispatch_message calls the TIMERPROC directly, and SetWindowTextA
/// sends an A message).
#[test]
fn timer_proc_under_dispatch_message_w() {
    in_own_process(
        concat!(module_path!(), "::timer_proc_under_dispatch_message_w"),
        || {
            const WM_TIMER: u32 = 0x0113;
            const MSG_AT: u32 = STR + 0x380;
            const TEXT: u32 = STR + 0x300;
            let mut e = env();
            let ctx = &mut e.ctx;
            with_blocks(ctx, false);
            let ad = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
            crate::guest::write_bytes(&mut ctx.memory, TEXT, b"Tick\0");
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    if a[1] == WM_TIMER {
                        // (The dialog procedure, this callback again, isn't run nested: eax 0
                        // is its answer.)
                        ctx.cpu.regs.eax = 0;
                        SetWindowTextA(ctx, HWND::from_raw(a[0]), Ptr::new(TEXT));
                    }
                    ctx.cpu.regs.eax = 0;
                }))
            });
            ctx.memory
                .write::<[u32; 7]>(MSG_AT, [ad.to_raw(), WM_TIMER, 1, CALLBACK_4, 0, 0, 0]);
            DispatchMessageW(ctx, Ptr::new(MSG_AT));
            assert_eq!(title(ctx, ad), b"Tick");
        },
    );
}
