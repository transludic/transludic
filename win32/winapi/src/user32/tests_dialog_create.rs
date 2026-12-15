//! A dialog made from its template (dlgmodal slice 1): the dialog window through CreateWindowEx
//! with the template's caption, style and size in dialog units, and one control per item, made
//! before WM_INITDIALOG. Expected values from Windows' documented behaviour (DLGTEMPLATE,
//! MapDialogRect: x * baseunitX / 4, y * baseunitY / 8; MS Sans Serif 8 at 96 dpi has base units
//! 6 x 13) and Wine 12 (dlls/user32/dialog.c DIALOG_CreateIndirect, DIALOG_CreateControls32;
//! dlls/user32/tests/dialog.c test_GetDlgItem, test_create_controls).

use std::{cell::RefCell, rc::Rc};

use runtime::Context;

use crate::{
    POINT, Ptr, RECT,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

/// Where the template goes in guest memory.
const TEMPLATE: u32 = 0x1_0000;
/// Scratch for strings and rects read back.
const OUT: u32 = 0x1_8000;

const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const DS_SETFONT: u32 = 0x40;
const DS_MODALFRAME: u32 = 0x80;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const WM_INITDIALOG: u32 = 0x0110;
const DM_GETDEFID: u32 = 0x0400;
const DC_HASDEFID: u32 = 0x534b;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(|u| u.to_le_bytes())
        .collect()
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// One item: (style, x, y, cx, cy, id, class ordinal, text).
pub(crate) type Item = (u32, i16, i16, i16, i16, u16, u16, &'static str);

/// A DLGTEMPLATE with DS_SETFONT (MS Sans Serif 8), 100 x 48 dialog units, `items`.
pub(crate) fn template(style: u32, title: &str, items: &[Item]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&(style | DS_SETFONT).to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes()); // dwExtendedStyle
    v.extend_from_slice(&(items.len() as u16).to_le_bytes());
    for n in [7i16, 9, 100, 48] {
        v.extend_from_slice(&n.to_le_bytes());
    }
    v.extend_from_slice(&[0, 0, 0, 0]); // no menu, the default class
    v.extend(wide(title));
    v.extend_from_slice(&8u16.to_le_bytes()); // point size
    v.extend(wide("MS Sans Serif"));
    for &(style, x, y, cx, cy, id, class, text) in items {
        pad4(&mut v);
        v.extend_from_slice(&style.to_le_bytes());
        v.extend_from_slice(&0u32.to_le_bytes());
        for n in [x, y, cx, cy] {
            v.extend_from_slice(&n.to_le_bytes());
        }
        v.extend_from_slice(&id.to_le_bytes());
        v.extend_from_slice(&0xffffu16.to_le_bytes());
        v.extend_from_slice(&class.to_le_bytes());
        v.extend(wide(text));
        v.extend_from_slice(&[0, 0]); // no creation data
    }
    v
}

/// A static text, then the default push button (the first WS_TABSTOP control).
const ITEMS: &[Item] = &[
    (WS_CHILD | WS_VISIBLE, 10, 40, 80, 8, 101, 0x82, "Hello"),
    (
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
        10,
        16,
        40,
        16,
        100,
        0x80,
        "OK",
    ),
];

/// Calls of the dialog procedure: (hwnd, msg, wParam, lParam, GetDlgItem(hwnd, 100) then).
type Calls = Rc<RefCell<Vec<[u32; 5]>>>;

fn with_proc(ctx: &mut Context) -> Calls {
    let _ = ctx;
    let calls: Calls = Rc::new(RefCell::new(Vec::new()));
    let c2 = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            let item = GetDlgItem(ctx, HWND::from_raw(a[0]), 100).to_raw();
            c2.borrow_mut().push([a[0], a[1], a[2], a[3], item]);
            ctx.cpu.regs.eax = (a[1] == WM_INITDIALOG) as u32;
        }))
    });
    calls
}

fn create(ctx: &mut Context, style: u32, param: u32) -> HWND {
    let t = template(style, "Title", ITEMS);
    crate::guest::write_bytes(&mut ctx.memory, TEMPLATE, &t);
    CreateDialogIndirectParamA(
        ctx,
        0x40_0000,
        TEMPLATE,
        HWND::null(),
        Ptr::new(CALLBACK_4),
        param,
    )
}

/// THE SWITCH on (dialog_modal): dialogs are made from their templates.
fn switch_on() {
    // SAFETY: in its own process (in_own_process), single-threaded here.
    unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
}

/// THE SWITCH off (THESEUS_DIALOG=fake, the opt-out): the old stand-ins.
fn switch_off() {
    // SAFETY: in its own process (in_own_process), single-threaded here.
    unsafe { envvar::set_var("THESEUS_DIALOG", "fake") };
}

/// The window the host canvas shows, if there is one.
fn host() -> Option<u32> {
    state()
        .window
        .borrow()
        .as_ref()
        .map(|w| w.borrow().hwnd.to_raw())
}

/// Where the resource directory goes: RT_DIALOG (5), id 1, language 0x409, its data `tpl`.
const RSRC: u32 = 0x3_0000;
const RSRC_TEMPLATE: u32 = RSRC + 0x80;
fn dialog_resource(ctx: &mut Context, tpl: &[u8]) {
    crate::kernel32::init_state(0, RSRC..RSRC + 0x80);
    let w32 = |ctx: &mut Context, off: u32, v: u32| ctx.memory.write::<u32>(RSRC + off, v);
    let ids = |ctx: &mut Context, off: u32| ctx.memory.write::<u16>(RSRC + off + 14, 1);
    ids(ctx, 0);
    w32(ctx, 0x10, 5);
    w32(ctx, 0x14, 0x8000_0018);
    ids(ctx, 0x18);
    w32(ctx, 0x28, 1);
    w32(ctx, 0x2c, 0x8000_0030);
    ids(ctx, 0x30);
    w32(ctx, 0x40, 0x409);
    w32(ctx, 0x44, 0x50);
    w32(ctx, 0x50, RSRC_TEMPLATE); // (image base 0: the RVA is the address)
    w32(ctx, 0x54, tpl.len() as u32);
    crate::guest::write_bytes(&mut ctx.memory, RSRC_TEMPLATE, tpl);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
}

fn text(ctx: &mut Context, hwnd: HWND) -> String {
    let n = GetWindowTextA(ctx, hwnd, OUT, 64);
    let b = ctx.memory.bytes[OUT as usize..][..n.max(0) as usize].to_vec();
    String::from_utf8_lossy(&b).into_owned()
}

fn class(ctx: &mut Context, hwnd: HWND) -> String {
    let n = GetClassNameA(ctx, hwnd, OUT, 64);
    let b = ctx.memory.bytes[OUT as usize..][..n.max(0) as usize].to_vec();
    String::from_utf8_lossy(&b).into_owned()
}

fn client(ctx: &mut Context, hwnd: HWND) -> (i32, i32) {
    assert!(GetClientRect(ctx, hwnd, Ptr::new(OUT)));
    let r = Ptr::<RECT>::new(OUT).read(&ctx.memory).unwrap();
    (r.right - r.left, r.bottom - r.top)
}

/// The template's items are controls of the dialog: their class, text, id and parent.
/// (Wine: DIALOG_CreateControls32; issue 1032's no_dialog_controls.)
#[test]
fn controls_from_template() {
    in_own_process(concat!(module_path!(), "::controls_from_template"), || {
        switch_on();
        let mut ctx = context();
        let ctx = &mut ctx;
        with_proc(ctx);
        let dlg = create(ctx, WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME, 0);
        assert!(!dlg.is_null());
        let ok = GetDlgItem(ctx, dlg, 100);
        let hello = GetDlgItem(ctx, dlg, 101);
        assert!(!ok.is_null() && !hello.is_null());
        assert!(class(ctx, ok).eq_ignore_ascii_case("button"));
        assert!(class(ctx, hello).eq_ignore_ascii_case("static"));
        assert_eq!(text(ctx, ok), "OK");
        assert_eq!(text(ctx, hello), "Hello");
        assert_eq!(GetParent(ctx, ok), dlg);
        assert_ne!(GetWindowLongA(ctx, ok, -16) & WS_CHILD, 0); // GWL_STYLE
        assert_eq!(GetWindowLongA(ctx, ok, -12), 100); // GWL_ID
        assert_eq!(text(ctx, dlg), "Title");
        // BS_DEFPUSHBUTTON: the dialog's default id.
        assert_eq!(
            SendMessageA(ctx, dlg, DM_GETDEFID, 0, 0),
            (DC_HASDEFID << 16) | 100
        );
    });
}

/// Sizes in dialog units through the font's base units (MS Sans Serif 8: 6 x 13): the dialog's
/// client area is 100 x 48 units = 150 x 78 pixels, the button's 40 x 16 = 60 x 26, at 15, 26.
#[test]
fn dialog_units_to_pixels() {
    in_own_process(concat!(module_path!(), "::dialog_units_to_pixels"), || {
        switch_on();
        let mut ctx = context();
        let ctx = &mut ctx;
        with_proc(ctx);
        let dlg = create(ctx, WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME, 0);
        assert!(!dlg.is_null());
        assert_eq!(client(ctx, dlg), (150, 78));
        let ok = GetDlgItem(ctx, dlg, 100);
        assert_eq!(client(ctx, ok), (60, 26));
        // The button's origin in the dialog's client area.
        assert!(GetWindowRect(ctx, ok, Ptr::new(OUT)));
        let w = Ptr::<RECT>::new(OUT).read(&ctx.memory).unwrap();
        let pt = Ptr::<POINT>::new(OUT + 0x40);
        let _ = pt.write(
            &mut ctx.memory,
            POINT {
                x: w.left,
                y: w.top,
            },
        );
        ScreenToClient(ctx, dlg, pt.addr);
        let p = pt.read(&ctx.memory).unwrap();
        assert_eq!((p.x, p.y), (15, 26));
    });
}

/// WM_INITDIALOG comes after the controls exist; its wParam is the first WS_TABSTOP control
/// (the button, not the static before it), its lParam the init param (Wine:
/// DIALOG_CreateIndirect: GetNextDlgTabItem(hwnd, 0, FALSE)).
#[test]
fn initdialog_after_controls() {
    in_own_process(
        concat!(module_path!(), "::initdialog_after_controls"),
        || {
            switch_on();
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = with_proc(ctx);
            let dlg = create(ctx, WS_POPUP | WS_CAPTION | DS_MODALFRAME, 0x1234);
            assert!(!dlg.is_null());
            let ok = GetDlgItem(ctx, dlg, 100).to_raw();
            let init: Vec<_> = calls
                .borrow()
                .iter()
                .filter(|c| c[1] == WM_INITDIALOG)
                .copied()
                .collect();
            assert_eq!(init, vec![[dlg.to_raw(), WM_INITDIALOG, ok, 0x1234, ok]]);
        },
    );
}

/// The template's WS_VISIBLE shows the dialog after WM_INITDIALOG; without it it stays hidden.
#[test]
fn visible_from_template() {
    in_own_process(concat!(module_path!(), "::visible_from_template"), || {
        switch_on();
        let mut ctx = context();
        let ctx = &mut ctx;
        with_proc(ctx);
        let shown = create(ctx, WS_POPUP | WS_CAPTION | WS_VISIBLE, 0);
        assert!(IsWindowVisible(ctx, shown));
        let hidden = create(ctx, WS_POPUP | WS_CAPTION, 0);
        assert!(!hidden.is_null());
        assert!(!IsWindowVisible(ctx, hidden));
    });
}

/// THE SWITCH off (THESEUS_DIALOG=fake): CreateDialogIndirectParamA makes nothing (NULL), as before dlgmodal.
#[test]
fn switch_off_indirect_is_null() {
    in_own_process(
        concat!(module_path!(), "::switch_off_indirect_is_null"),
        || {
            switch_off();
            let mut ctx = context();
            let ctx = &mut ctx;
            with_proc(ctx);
            let dlg = create(ctx, WS_POPUP | WS_CAPTION | WS_VISIBLE, 0);
            assert!(dlg.is_null());
            assert_eq!(host(), None);
        },
    );
}

/// THE SWITCH off: CreateDialogParam's resource template still gives the stand-in dialog
/// (wnd::create_dialog) whatever the template says: hidden although WS_VISIBLE, no controls,
/// made although a control's class (ordinal 0x99) is unknown, and never the host canvas
/// although no main window exists yet (Deus Ex and UT create one at startup).
#[test]
fn switch_off_param_is_stand_in() {
    in_own_process(
        concat!(module_path!(), "::switch_off_param_is_stand_in"),
        || {
            switch_off();
            let mut ctx = context();
            let ctx = &mut ctx;
            with_proc(ctx);
            let items: &[Item] = &[(WS_CHILD | WS_VISIBLE, 1, 1, 9, 9, 100, 0x99, "?")];
            dialog_resource(
                ctx,
                &template(WS_POPUP | WS_CAPTION | WS_VISIBLE, "T", items),
            );
            let dlg = CreateDialogParamA(ctx, 0, 1, HWND::null(), CALLBACK_4, 0);
            assert!(!dlg.is_null());
            assert!(!IsWindowVisible(ctx, dlg));
            assert!(GetDlgItem(ctx, dlg, 100).is_null());
            assert_eq!(host(), None);
        },
    );
}

/// THE SWITCH on: a dialog made before the main window, even WS_VISIBLE, never becomes the
/// host canvas (dialogs go on the canvas, not in place of it); the main window made after
/// does.
#[test]
fn dialog_never_host_canvas() {
    in_own_process(
        concat!(module_path!(), "::dialog_never_host_canvas"),
        || {
            switch_on();
            let mut ctx = context();
            let ctx = &mut ctx;
            with_proc(ctx);
            let dlg = create(ctx, WS_POPUP | WS_CAPTION | WS_VISIBLE, 0);
            assert!(!dlg.is_null());
            assert!(IsWindowVisible(ctx, dlg));
            assert_ne!(host(), Some(dlg.to_raw()));
            crate::guest::write_bytes(&mut ctx.memory, OUT, b"static\0");
            let main = CreateWindowExA(
                ctx,
                0,
                Ptr::new(OUT),
                Ptr::new(0),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                crate::FromABIParam::from_abi(64),
                crate::FromABIParam::from_abi(48),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!main.is_null());
            assert_eq!(host(), Some(main.to_raw()));
        },
    );
}

/// Control class ordinals 0..5 name the same classes as 0x80..0x85 (Wine: DIALOG_GetControl32
/// folds the one range onto the other).
#[test]
fn low_class_ordinals() {
    in_own_process(concat!(module_path!(), "::low_class_ordinals"), || {
        switch_on();
        let mut ctx = context();
        let ctx = &mut ctx;
        with_proc(ctx);
        let items: &[Item] = &[
            (WS_CHILD | WS_VISIBLE, 1, 1, 20, 9, 100, 0, "B"),
            (WS_CHILD | WS_VISIBLE, 1, 20, 20, 9, 101, 2, "S"),
        ];
        let t = template(WS_POPUP | WS_CAPTION, "T", items);
        crate::guest::write_bytes(&mut ctx.memory, TEMPLATE, &t);
        let dlg = CreateDialogIndirectParamA(
            ctx,
            0x40_0000,
            TEMPLATE,
            HWND::null(),
            Ptr::new(CALLBACK_4),
            0,
        );
        assert!(!dlg.is_null());
        let b = GetDlgItem(ctx, dlg, 100);
        let st = GetDlgItem(ctx, dlg, 101);
        assert!(class(ctx, b).eq_ignore_ascii_case("button"));
        assert!(class(ctx, st).eq_ignore_ascii_case("static"));
    });
}

/// THE SWITCH on: a WS_VISIBLE dialog shown while the main window is still hidden doesn't take
/// the host canvas over from it (wnd::take_host_window; Unreal's hidden log window is the case
/// that hand-over is for, not dialogs).
#[test]
fn dialog_never_takes_host_over() {
    in_own_process(
        concat!(module_path!(), "::dialog_never_takes_host_over"),
        || {
            switch_on();
            let mut ctx = context();
            let ctx = &mut ctx;
            with_proc(ctx);
            crate::guest::write_bytes(&mut ctx.memory, OUT, b"static\0");
            let main = CreateWindowExA(
                ctx,
                0,
                Ptr::new(OUT),
                Ptr::new(0),
                WS_POPUP,
                0,
                0,
                crate::FromABIParam::from_abi(64),
                crate::FromABIParam::from_abi(48),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!main.is_null());
            assert_eq!(host(), Some(main.to_raw()));
            let dlg = create(ctx, WS_POPUP | WS_CAPTION | WS_VISIBLE, 0);
            assert!(IsWindowVisible(ctx, dlg));
            assert_eq!(host(), Some(main.to_raw()));
        },
    );
}

/// Wine: dlls/user32/tests/dialog.c test_focus, FOCUS_TEST_DIALOG_2 (one LTEXT, id 200, no
/// WS_TABSTOP) made with no dialog procedure: after SetFocus(NULL), WM_ACTIVATE(WA_ACTIVE) sets
/// no focus (DEFDLG_RestoreFocus(justActivate) with nothing saved), WM_SETFOCUS puts it on the
/// label (no tab stop: the first visible enabled control). The last assertion comes from Wine's
/// source, not a Wine test: WM_ACTIVATE(WA_INACTIVE) saves the focus, and the next
/// WM_ACTIVATE(WA_ACTIVE) restores it (dlls/user32/defdlg.c DEFDLG_Proc WM_ACTIVATE,
/// DEFDLG_SaveFocus, DEFDLG_RestoreFocus).
#[test]
fn setfocus_restores_focus() {
    in_own_process(concat!(module_path!(), "::setfocus_restores_focus"), || {
        const WM_ACTIVATE: u32 = 0x0006;
        const WM_SETFOCUS: u32 = 0x0007;
        switch_on();
        let mut ctx = context();
        let ctx = &mut ctx;
        let items: &[Item] = &[(
            WS_CHILD | WS_VISIBLE,
            4,
            4,
            50,
            14,
            200,
            0x82,
            "Hello world",
        )];
        let t = template(
            WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME,
            "Test dialog",
            items,
        );
        crate::guest::write_bytes(&mut ctx.memory, TEMPLATE, &t);
        let dlg =
            CreateDialogIndirectParamA(ctx, 0x40_0000, TEMPLATE, HWND::null(), Ptr::new(0), 0);
        assert!(!dlg.is_null());
        let label = GetDlgItem(ctx, dlg, 200);
        assert!(!label.is_null());
        SetFocus(ctx, HWND::null());
        SendMessageA(ctx, dlg, WM_ACTIVATE, 1, 0);
        assert_eq!(GetFocus(ctx), HWND::null(), "focus set on WM_ACTIVATE");
        SetFocus(ctx, HWND::null());
        SendMessageA(ctx, dlg, WM_SETFOCUS, 0, 0);
        assert_eq!(
            GetFocus(ctx),
            label,
            "focus not on the label after WM_SETFOCUS"
        );
        SendMessageA(ctx, dlg, WM_ACTIVATE, 0, 0);
        SetFocus(ctx, HWND::null());
        SendMessageA(ctx, dlg, WM_ACTIVATE, 1, 0);
        assert_eq!(GetFocus(ctx), label, "WA_ACTIVE restores the saved focus");
        DestroyWindow(ctx, dlg);
    });
}
