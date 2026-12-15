//! MessageBox on the modal dialog loop (dlgmodal slice 3): under THE SWITCH (dialog_modal) a
//! message box is a real dialog made from a template in memory (Wine: dlls/user32/msgbox.c
//! MSGBOX_OnInit's buttons for the MB_TYPEMASK type), run by DialogBox's loop, and its answer is
//! the button clicked. THESEUS_DIALOG_AUTO names a message box by its caption. With
//! THESEUS_DIALOG=fake the old answer stays (the default button, misc.rs message_box_answer).

use runtime::Context;

use crate::{
    Ptr,
    test_util::{CALLBACK_3, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_8000;
const MB_YESNO: u32 = 4;
const IDYES: u32 = 6;
const IDNO: u32 = 7;
const IDOK: u32 = 1;
const IDCANCEL: u32 = 2;
const MB_OK: u32 = 0;
const MB_OKCANCEL: u32 = 1;
const MB_YESNOCANCEL: u32 = 3;
const MB_DEFBUTTON2: u32 = 0x100;
const WH_CBT: i32 = 5;
const HCBT_ACTIVATE: u32 = 5;
const WM_KEYDOWN: u32 = 0x0100;
const WM_COMMAND: u32 = 0x0111;
const VK_RETURN: u32 = 0x0d;
const VK_ESCAPE: u32 = 0x1b;
/// The message text's static control (Wine: dlls/user32/resources.h MSGBOX_IDTEXT).
const MSGBOX_IDTEXT: i32 = 0xffff;
const BUF: u32 = 0x1_9000;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn message_box(ctx: &mut Context, text: &str, caption: &str, utype: u32) -> u32 {
    let mut b = text.as_bytes().to_vec();
    b.push(0);
    let cap = STR + b.len() as u32;
    b.extend_from_slice(caption.as_bytes());
    b.push(0);
    crate::guest::write_bytes(&mut ctx.memory, STR, &b);
    MessageBoxA(ctx, HWND::null(), Ptr::new(STR), Ptr::new(cap), utype)
}

/// THESEUS_DIALOG_AUTO=<caption>:<button text> clicks that button of the message box: MB_YESNO
/// answered "No" returns IDNO (Wine: MSGBOX_DlgProc ends the dialog with the clicked id).
#[test]
fn auto_answer_picks_button() {
    in_own_process(
        concat!(module_path!(), "::auto_answer_picks_button"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG_AUTO", "Question:No") };
            let mut ctx = context();
            assert_eq!(
                message_box(&mut ctx, "Proceed?", "Question", MB_YESNO),
                IDNO
            );
        },
    );
}

/// THE SWITCH off (THESEUS_DIALOG=fake): the default button's id, as before (no dialog).
#[test]
fn switch_off_default_answer() {
    in_own_process(
        concat!(module_path!(), "::switch_off_default_answer"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG", "fake") };
            let mut ctx = context();
            assert_eq!(
                message_box(&mut ctx, "Proceed?", "Question", MB_YESNO),
                IDYES
            );
        },
    );
}

/// A WH_CBT hook that runs `press` on the message box when HCBT_ACTIVATE names it (Wine:
/// dlls/user32/tests/dialog.c msgbox_hook_proc); the number of hook calls is returned too.
fn with_hook(
    ctx: &mut Context,
    press: impl Fn(&mut Context, HWND) + 'static,
) -> std::rc::Rc<std::cell::Cell<u32>> {
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let press = std::rc::Rc::new(press);
    fn install(
        press: std::rc::Rc<dyn Fn(&mut Context, HWND)>,
        c: std::rc::Rc<std::cell::Cell<u32>>,
    ) {
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
                install(press.clone(), c.clone());
                if addr == CALLBACK_3 {
                    c.set(c.get() + 1);
                    let dlg = HWND::from_raw(a[1]);
                    if a[0] == HCBT_ACTIVATE && !GetDlgItem(ctx, dlg, MSGBOX_IDTEXT).is_null() {
                        press(ctx, dlg);
                    }
                    ctx.cpu.regs.eax = 0;
                }
            }))
        });
    }
    install(press, calls.clone());
    let tid = ctx.thread_id;
    assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid), 0);
    calls
}

fn text_of(ctx: &mut Context, h: HWND) -> String {
    let n = GetWindowTextA(ctx, h, BUF, 64).max(0) as usize;
    String::from_utf8_lossy(&ctx.memory.bytes[BUF as usize..BUF as usize + n]).into_owned()
}

/// Wine: dlls/user32/tests/dialog.c test_MessageBox: under the hook, the message box is a window
/// captioned with the caption, its text in the 0xffff static; pressing Cancel answers IDCANCEL.
/// (The test's WM_LBUTTONDOWN/UP on the button is its BN_CLICKED to the dialog here: the
/// button control's mouse handling is dlgmodal slice 4.)
#[test]
fn hook_presses_cancel() {
    in_own_process(concat!(module_path!(), "::hook_presses_cancel"), || {
        // SAFETY: in its own process (in_own_process), single-threaded here.
        unsafe { std::env::set_var("THESEUS_DIALOG", "real") };
        let mut ctx = context();
        let seen = std::rc::Rc::new(std::cell::RefCell::new((String::new(), String::new())));
        let s = seen.clone();
        with_hook(&mut ctx, move |ctx, dlg| {
            let cap = text_of(ctx, dlg);
            let t = GetDlgItem(ctx, dlg, MSGBOX_IDTEXT);
            let txt = text_of(ctx, t);
            *s.borrow_mut() = (cap, txt);
            let cancel = GetDlgItem(ctx, dlg, IDCANCEL as i32).to_raw();
            assert_ne!(cancel, 0);
            SendMessageA(ctx, dlg, WM_COMMAND, IDCANCEL, cancel);
        });
        assert_eq!(
            message_box(&mut ctx, "Text", "MSGBOX caption", MB_OKCANCEL),
            IDCANCEL
        );
        assert_eq!(
            *seen.borrow(),
            ("MSGBOX caption".to_string(), "Text".to_string())
        );
    });
}

/// Esc answers IDCANCEL only when the box has a Cancel button; MB_OK's Esc answers IDOK; with
/// neither (MB_YESNO) Esc does nothing (Windows: MessageBox's documented return value; Wine's
/// MSGBOX_DlgProc ends any box with IDCANCEL). The Esc goes through the modal loop's
/// IsDialogMessage, as a key would.
#[test]
fn escape_needs_a_cancel_button() {
    in_own_process(
        concat!(module_path!(), "::escape_needs_a_cancel_button"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG", "real") };
            let mut ctx = context();
            with_hook(&mut ctx, |ctx, dlg| {
                PostMessageA(ctx, dlg, WM_KEYDOWN, VK_ESCAPE, 0);
                // (Only MB_YESNO gets here: the others ended on the Esc.)
                PostMessageA(ctx, dlg, WM_COMMAND, IDNO, 0);
            });
            assert_eq!(message_box(&mut ctx, "Proceed?", "Q", MB_YESNO), IDNO);
            assert_eq!(
                message_box(&mut ctx, "Proceed?", "Q", MB_OKCANCEL),
                IDCANCEL
            );
            assert_eq!(message_box(&mut ctx, "Proceed?", "Q", MB_OK), IDOK);
        },
    );
}

/// Enter clicks the default button, MB_DEFBUTTON2 the second shown (Wine: MSGBOX_OnInit's
/// (MB_DEFMASK >> 8)th button in buttonOrder gets the focus and BS_DEFPUSHBUTTON).
#[test]
fn enter_clicks_the_default_button() {
    in_own_process(
        concat!(module_path!(), "::enter_clicks_the_default_button"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG", "real") };
            let mut ctx = context();
            with_hook(&mut ctx, |ctx, dlg| {
                PostMessageA(ctx, dlg, WM_KEYDOWN, VK_RETURN, 0);
            });
            assert_eq!(
                message_box(&mut ctx, "Save?", "Q", MB_YESNOCANCEL | MB_DEFBUTTON2),
                IDNO
            );
            assert_eq!(message_box(&mut ctx, "Save?", "Q", MB_YESNOCANCEL), IDYES);
        },
    );
}

/// MessageBoxW: the same dialog from UTF-16 strings (Wine: MessageBoxW -> MessageBoxIndirectW).
#[test]
fn wide_auto_answer() {
    in_own_process(concat!(module_path!(), "::wide_auto_answer"), || {
        // SAFETY: in its own process (in_own_process), single-threaded here.
        unsafe { std::env::set_var("THESEUS_DIALOG_AUTO", "Frage:Cancel") };
        let mut ctx = context();
        let w = |s: &str| {
            let mut b: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
            b.extend_from_slice(&[0, 0]);
            b
        };
        crate::guest::write_bytes(&mut ctx.memory, STR, &w("Weiter?"));
        crate::guest::write_bytes(&mut ctx.memory, STR + 0x100, &w("Frage"));
        assert_eq!(
            MessageBoxW(
                &mut ctx,
                HWND::null(),
                Ptr::new(STR),
                Ptr::new(STR + 0x100),
                MB_YESNOCANCEL
            ),
            IDCANCEL
        );
    });
}

/// THE SWITCH off (THESEUS_DIALOG=fake): exactly the old MessageBox: no window made (the hook never called), the
/// default button's id, and the "no dialog is shown" faked line.
#[test]
fn switch_off_makes_no_window() {
    in_own_process(
        concat!(module_path!(), "::switch_off_makes_no_window"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG", "fake") };
            let mut ctx = context();
            let calls = with_hook(&mut ctx, |_, _| {});
            assert_eq!(
                message_box(&mut ctx, "Save?", "Q", MB_YESNOCANCEL | MB_DEFBUTTON2),
                IDNO
            );
            assert_eq!(calls.get(), 0);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.2.contains("no dialog is shown")),
            );
        },
    );
}
