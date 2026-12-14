//! Modal dialogs (dlgmodal slice 2): DialogBoxIndirectParam runs the dialog's own procedure in a
//! modal loop until EndDialog, and returns EndDialog's result; the owner is disabled meanwhile.
//! Only with THESEUS_DIALOG=real or THESEUS_DIALOG_AUTO set until dialogs are drawn on the canvas
//! (dlgmodal-NOTES "RULE"); without them the old answer stays (dialog.rs dialog_box). Expected
//! values from Wine 12 dlls/user32/dialog.c DIALOG_DoDialogBox, EndDialog and its tests
//! (dlls/user32/tests/dialog.c test_DialogBoxParam: EndDialog from WM_INITDIALOG returns at once,
//! the dialog never shown).

use std::{cell::RefCell, rc::Rc};

use runtime::Context;

use crate::{
    Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const TEMPLATE: u32 = 0x1_0000;
const STR: u32 = 0x1_8000;

const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const DS_SETFONT: u32 = 0x40;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const WM_INITDIALOG: u32 = 0x0110;
const WM_COMMAND: u32 = 0x0111;
const IDOK: u32 = 1;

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

/// A dialog with an OK (IDOK, default) and a "Later" (id 100) button.
fn template() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&(WS_POPUP | WS_CAPTION | DS_SETFONT).to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    for n in [0i16, 0, 100, 40] {
        v.extend_from_slice(&n.to_le_bytes());
    }
    v.extend_from_slice(&[0, 0, 0, 0]);
    v.extend(wide("Modal"));
    v.extend_from_slice(&8u16.to_le_bytes());
    v.extend(wide("MS Sans Serif"));
    for (id, style, text) in [
        (IDOK as u16, BS_DEFPUSHBUTTON | WS_TABSTOP, "OK"),
        (100, WS_TABSTOP, "Later"),
    ] {
        while v.len() % 4 != 0 {
            v.push(0);
        }
        v.extend_from_slice(&(style | WS_CHILD | WS_VISIBLE).to_le_bytes());
        v.extend_from_slice(&0u32.to_le_bytes());
        for n in [10i16, 10, 40, 14] {
            v.extend_from_slice(&n.to_le_bytes());
        }
        v.extend_from_slice(&id.to_le_bytes());
        v.extend_from_slice(&[0xff, 0xff, 0x80, 0]);
        v.extend(wide(text));
        v.extend_from_slice(&[0, 0]);
    }
    v
}

/// What the dialog procedure saw: (msg, wParam, lParam, owner enabled then, dialog visible then).
type Seen = Rc<RefCell<Vec<(u32, u32, u32, bool, bool)>>>;

/// A dialog procedure: at WM_INITDIALOG `on_init` (with the dialog); at WM_COMMAND EndDialog
/// with the command's id + 0x1000.
fn install(owner: HWND, on_init: impl Fn(&mut Context, HWND) + 'static) -> Seen {
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let s2 = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            let dlg = HWND::from_raw(a[0]);
            let enabled = owner.is_null() || IsWindowEnabled(ctx, owner);
            let visible = IsWindowVisible(ctx, dlg);
            if matches!(a[1], WM_INITDIALOG | WM_COMMAND) {
                s2.borrow_mut().push((a[1], a[2], a[3], enabled, visible));
            }
            ctx.cpu.regs.eax = match a[1] {
                WM_INITDIALOG => {
                    on_init(ctx, dlg);
                    1
                }
                WM_COMMAND => {
                    EndDialog(ctx, dlg, ((a[2] & 0xffff) + 0x1000) as i32);
                    1
                }
                _ => 0,
            };
        }))
    });
    seen
}

fn dialog_box(ctx: &mut Context, owner: HWND) -> i32 {
    crate::guest::write_bytes(&mut ctx.memory, TEMPLATE, &template());
    DialogBoxIndirectParamA(ctx, 0x40_0000, TEMPLATE, owner, Ptr::new(CALLBACK_4), 0x77)
}

fn owner_window(ctx: &mut Context) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, STR, b"static\0");
    let w = CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR),
        Ptr::new(0),
        WS_POPUP | WS_VISIBLE,
        0,
        0,
        crate::FromABIParam::from_abi(50),
        crate::FromABIParam::from_abi(50),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!w.is_null());
    w
}

/// EndDialog from WM_INITDIALOG: DialogBox returns its result at once, the dialog never shown
/// (Wine: DIALOG_DoDialogBox checks DF_END before its loop).
#[test]
fn end_dialog_in_initdialog() {
    in_own_process(
        concat!(module_path!(), "::end_dialog_in_initdialog"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG", "real") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = install(HWND::null(), |ctx, dlg| {
                EndDialog(ctx, dlg, 0x1234);
            });
            assert_eq!(dialog_box(ctx, HWND::null()), 0x1234);
            let seen = seen.borrow();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].0, WM_INITDIALOG);
            assert_eq!(seen[0].2, 0x77); // the init param
            assert!(!seen[0].4); // not shown
        },
    );
}

/// A command posted at WM_INITDIALOG comes through the modal loop to the dialog procedure,
/// whose EndDialog ends the loop with its result. The owner is disabled while the dialog runs
/// and enabled again after (Wine: DIALOG_CreateIndirect disables it, EndDialog enables it).
#[test]
fn posted_command_ends_loop() {
    in_own_process(
        concat!(module_path!(), "::posted_command_ends_loop"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG", "real") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let owner = owner_window(ctx);
            let seen = install(owner, |ctx, dlg| {
                PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
            });
            assert_eq!(dialog_box(ctx, owner), 0x1001);
            let seen = seen.borrow();
            let kinds: Vec<u32> = seen.iter().map(|s| s.0).collect();
            assert_eq!(kinds, vec![WM_INITDIALOG, WM_COMMAND]);
            assert!(!seen[0].3, "owner disabled at WM_INITDIALOG");
            assert!(!seen[1].3, "owner disabled while the loop runs");
            assert!(IsWindowEnabled(ctx, owner), "owner enabled after");
        },
    );
}

/// THESEUS_DIALOG_AUTO=<template>:<button> clicks the button through the loop: the dialog
/// procedure gets WM_COMMAND (id, BN_CLICKED; the button) and ends the dialog itself.
#[test]
fn auto_answer_clicks_button() {
    in_own_process(
        concat!(module_path!(), "::auto_answer_clicks_button"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG_AUTO", "*:100") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = install(HWND::null(), |_, _| {});
            assert_eq!(dialog_box(ctx, HWND::null()), 0x1064);
            let seen = seen.borrow();
            let cmd = seen.iter().find(|s| s.0 == WM_COMMAND).copied().unwrap();
            assert_eq!(cmd.1, 100); // (BN_CLICKED << 16) | 100
            assert_ne!(cmd.2, 0); // the button's window
            assert!(cmd.4, "shown before the click");
        },
    );
}

/// Without THESEUS_DIALOG/THESEUS_DIALOG_AUTO, the old answer: the default button's id, the
/// procedure never run (faked, logged).
#[test]
fn default_is_still_answered() {
    in_own_process(
        concat!(module_path!(), "::default_is_still_answered"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = install(HWND::null(), |_, _| {});
            assert_eq!(dialog_box(ctx, HWND::null()), IDOK as i32);
            assert!(seen.borrow().is_empty());
        },
    );
}
