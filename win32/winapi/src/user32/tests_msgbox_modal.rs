//! MessageBox on the modal dialog loop (dlgmodal slice 3): under THE SWITCH (dialog_modal) a
//! message box is a real dialog made from a template in memory (Wine: dlls/user32/msgbox.c
//! MSGBOX_OnInit's buttons for the MB_TYPEMASK type), run by DialogBox's loop, and its answer is
//! the button clicked. THESEUS_DIALOG_AUTO names a message box by its caption. Without the
//! switch the old answer stays (the default button, misc.rs message_box_answer).

use runtime::Context;

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_8000;
const MB_YESNO: u32 = 4;
const IDYES: u32 = 6;
const IDNO: u32 = 7;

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

/// Without THE SWITCH: the default button's id, as before (no dialog).
#[test]
fn switch_off_default_answer() {
    in_own_process(
        concat!(module_path!(), "::switch_off_default_answer"),
        || {
            let mut ctx = context();
            assert_eq!(
                message_box(&mut ctx, "Proceed?", "Question", MB_YESNO),
                IDYES
            );
        },
    );
}
