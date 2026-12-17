//! The dialog item functions on a real dialog's controls (dlgreal review round 1): the W text
//! functions, CheckDlgButton/IsDlgButtonChecked and Get/SetDlgItemInt reach GetDlgItem's control
//! as the A ones do (they were no_dialog_controls stubs). Expected values from Wine 12's
//! dlls/user32/dialog.c (SendDlgItemMessageW, SetDlgItemTextW, GetDlgItemTextW, CheckDlgButton,
//! IsDlgButtonChecked, SetDlgItemInt: "%d"/"%u", TRUE; GetDlgItemInt: strtol/strtoul of at most
//! 29 characters, 0 and *translated FALSE without digits or out of range) and button.c
//! (BM_SETCHECK capped at maxCheckState, BM_GETCHECK).

use runtime::Context;

use crate::{
    Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const TEMPLATE: u32 = 0x1_0000;
/// Scratch: strings and the translated flag.
const OUT: u32 = 0x1_8000;
const FLAG: u32 = 0x1_8800;

const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const BS_PUSHBUTTON: u32 = 0x0;
const BS_AUTOCHECKBOX: u32 = 0x3;
const BS_AUTO3STATE: u32 = 0x6;
const WM_INITDIALOG: u32 = 0x0110;

const EDIT: i32 = 102;
const CHECK: i32 = 103;
const TRI: i32 = 104;
const PUSH: i32 = 105;
const NONE: i32 = 999;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// A real dialog (THESEUS_DIALOG=real) with an edit control, a check box, a 3-state check box and
/// a push button.
fn dialog(ctx: &mut Context) -> HWND {
    // SAFETY: in its own process (in_own_process), single-threaded here.
    unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
    unsafe { envvar::remove_var("THESEUS_DIALOG_AUTO") };
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = (a[1] == WM_INITDIALOG) as u32;
        }))
    });
    let child = WS_CHILD | WS_VISIBLE | WS_TABSTOP;
    let t = super::tests_dialog_create::template(
        WS_POPUP | WS_CAPTION,
        "Items",
        &[
            (child, 4, 4, 60, 12, EDIT as u16, 0x81, ""),
            (
                child | BS_AUTOCHECKBOX,
                4,
                18,
                60,
                10,
                CHECK as u16,
                0x80,
                "Check",
            ),
            (
                child | BS_AUTO3STATE,
                4,
                30,
                60,
                10,
                TRI as u16,
                0x80,
                "Tri",
            ),
            (
                child | BS_PUSHBUTTON,
                70,
                4,
                24,
                14,
                PUSH as u16,
                0x80,
                "Go",
            ),
        ],
    );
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
    assert!(!GetDlgItem(ctx, dlg, EDIT).is_null());
    dlg
}

fn wide_at(ctx: &mut Context, at: u32, s: &str) {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain([0])
        .flat_map(|u| u.to_le_bytes())
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, at, &b);
}

fn read_wide(ctx: &Context, at: u32, n: usize) -> String {
    let u: Vec<u16> = (0..n as u32)
        .map(|i| ctx.memory.read::<u16>(at + 2 * i))
        .collect();
    String::from_utf16_lossy(&u)
}

fn text_a(ctx: &mut Context, dlg: HWND, id: i32) -> String {
    let n = GetDlgItemTextA(ctx, dlg, id, OUT, 64);
    let b = ctx.memory.bytes[OUT as usize..][..n as usize].to_vec();
    String::from_utf8_lossy(&b).into_owned()
}

fn set_a(ctx: &mut Context, dlg: HWND, id: i32, s: &str) {
    let b: Vec<u8> = s.bytes().chain([0]).collect();
    crate::guest::write_bytes(&mut ctx.memory, OUT, &b);
    assert!(SetDlgItemTextA(ctx, dlg, id, OUT));
}

/// GetDlgItemInt's value and *translated.
fn get_int(ctx: &mut Context, dlg: HWND, id: i32, signed: bool) -> (u32, u32) {
    ctx.memory.write::<u32>(FLAG, 0xdead);
    let v = GetDlgItemInt(ctx, dlg, id, Ptr::new(FLAG), signed);
    (v, ctx.memory.read::<u32>(FLAG))
}

#[test]
fn text_w_reaches_control() {
    in_own_process(concat!(module_path!(), "::text_w_reaches_control"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let dlg = dialog(ctx);
        wide_at(ctx, OUT + 0x100, "wide text");
        assert!(SetDlgItemTextW(ctx, dlg, EDIT, Ptr::new(OUT + 0x100)));
        assert_eq!(text_a(ctx, dlg, EDIT), "wide text");
        wide_at(ctx, OUT + 0x200, "xxxxxxxxxxxxxxxxxxxx");
        assert_eq!(
            GetDlgItemTextW(ctx, dlg, EDIT, Ptr::new(OUT + 0x200), 64),
            9
        );
        assert_eq!(read_wide(ctx, OUT + 0x200, 9), "wide text");
        assert_eq!(ctx.memory.read::<u16>(OUT + 0x200 + 18), 0);
        // SendDlgItemMessageW: WM_GETTEXTLENGTH (0x0e) from the control.
        assert_eq!(SendDlgItemMessageW(ctx, dlg, EDIT, 0x0e, 0, 0), 9);
        // No such control: FALSE, 0, the buffer emptied.
        assert!(!SetDlgItemTextW(ctx, dlg, NONE, Ptr::new(OUT + 0x100)));
        wide_at(ctx, OUT + 0x200, "zz");
        assert_eq!(
            GetDlgItemTextW(ctx, dlg, NONE, Ptr::new(OUT + 0x200), 64),
            0
        );
        assert_eq!(ctx.memory.read::<u16>(OUT + 0x200), 0);
        assert_eq!(SendDlgItemMessageW(ctx, dlg, NONE, 0x0e, 0, 0), 0);
    });
}

#[test]
fn item_int() {
    in_own_process(concat!(module_path!(), "::item_int"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let dlg = dialog(ctx);
        // SetDlgItemInt: "%d" signed, "%u" not; TRUE.
        assert!(SetDlgItemInt(ctx, dlg, EDIT, -5i32 as u32, true));
        assert_eq!(text_a(ctx, dlg, EDIT), "-5");
        assert_eq!(get_int(ctx, dlg, EDIT, true), (-5i32 as u32, 1));
        assert!(SetDlgItemInt(ctx, dlg, EDIT, 4_000_000_000, false));
        assert_eq!(text_a(ctx, dlg, EDIT), "4000000000");
        assert_eq!(get_int(ctx, dlg, EDIT, false), (4_000_000_000, 1));
        // strtol: past LONG_MAX is ERANGE: 0, not translated.
        assert_eq!(get_int(ctx, dlg, EDIT, true), (0, 0));
        // strtoul: past ULONG_MAX is ERANGE; a '-' negates.
        set_a(ctx, dlg, EDIT, "4294967296");
        assert_eq!(get_int(ctx, dlg, EDIT, false), (0, 0));
        set_a(ctx, dlg, EDIT, "-1");
        assert_eq!(get_int(ctx, dlg, EDIT, false), (u32::MAX, 1));
        set_a(ctx, dlg, EDIT, "-2147483648");
        assert_eq!(get_int(ctx, dlg, EDIT, true), (0x8000_0000, 1));
        // Leading white space and a sign; the number ends at the first non-digit.
        set_a(ctx, dlg, EDIT, " \t+12xyz");
        assert_eq!(get_int(ctx, dlg, EDIT, true), (12, 1));
        // No digits, an empty text: 0, not translated.
        set_a(ctx, dlg, EDIT, "abc");
        assert_eq!(get_int(ctx, dlg, EDIT, true), (0, 0));
        set_a(ctx, dlg, EDIT, "");
        assert_eq!(get_int(ctx, dlg, EDIT, false), (0, 0));
        // No such control: 0, not translated; SetDlgItemInt still TRUE.
        assert_eq!(get_int(ctx, dlg, NONE, true), (0, 0));
        assert!(SetDlgItemInt(ctx, dlg, NONE, 7, false));
        // A NULL translated pointer is allowed.
        set_a(ctx, dlg, EDIT, "42");
        assert_eq!(GetDlgItemInt(ctx, dlg, EDIT, Ptr::new(0), false), 42);
    });
}

#[test]
fn check_buttons() {
    in_own_process(concat!(module_path!(), "::check_buttons"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let dlg = dialog(ctx);
        const BST_CHECKED: u32 = 1;
        const BST_INDETERMINATE: u32 = 2;
        assert_eq!(IsDlgButtonChecked(ctx, dlg, CHECK), 0);
        assert!(CheckDlgButton(ctx, dlg, CHECK, BST_CHECKED));
        assert_eq!(IsDlgButtonChecked(ctx, dlg, CHECK), BST_CHECKED);
        // A check box's state is capped at BST_CHECKED, a 3-state one's at BST_INDETERMINATE,
        // a push button's at BST_UNCHECKED (button.c maxCheckState).
        assert!(CheckDlgButton(ctx, dlg, CHECK, BST_INDETERMINATE));
        assert_eq!(IsDlgButtonChecked(ctx, dlg, CHECK), BST_CHECKED);
        assert!(CheckDlgButton(ctx, dlg, TRI, BST_INDETERMINATE));
        assert_eq!(IsDlgButtonChecked(ctx, dlg, TRI), BST_INDETERMINATE);
        assert!(CheckDlgButton(ctx, dlg, PUSH, BST_CHECKED));
        assert_eq!(IsDlgButtonChecked(ctx, dlg, PUSH), 0);
        assert!(CheckDlgButton(ctx, dlg, CHECK, 0));
        assert_eq!(IsDlgButtonChecked(ctx, dlg, CHECK), 0);
        // No such control: CheckDlgButton TRUE, IsDlgButtonChecked 0.
        assert!(CheckDlgButton(ctx, dlg, NONE, BST_CHECKED));
        assert_eq!(IsDlgButtonChecked(ctx, dlg, NONE), 0);
    });
}
