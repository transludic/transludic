//! When a modal dialog is shown: Wine's DIALOG_DoDialogBox shows it the first time its queue goes
//! empty, or after the first WM_TIMER it dispatches, whichever comes first; never before the
//! loop's first message. Expected values ported from Wine 12 dlls/user32/tests/dialog.c
//! (timer_message_dlg_proc, test_timer_message; delayFocusDlgWinProc's "Modal dialogs should not
//! be shown until the message queue first goes empty").

use std::{cell::RefCell, rc::Rc};

use runtime::Context;

use crate::{
    Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const TEMPLATE: u32 = 0x1_0000;

const WS_POPUP: u32 = 0x8000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WM_INITDIALOG: u32 = 0x0110;
const WM_COMMAND: u32 = 0x0111;
const WM_TIMER: u32 = 0x0113;
const WM_USER: u32 = 0x0400;
const IDCANCEL: u32 = 2;

/// THESEUS_DIALOG=real draws the dialog in the canvas: with no program window, on a blank
/// 640x480 host canvas whose pixels (0x12c000 bytes) come from the process heap when the
/// dialog's WM_PAINT reaches BeginPaint. The process heap is sized as tests_dialog_canvas's to
/// hold them (a program's process heap grows: kernel32 process.rs's 32 MB growable heap).
fn context() -> Context {
    let ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x30_0000);
    ctx
}

/// A control-less popup dialog with a caption.
fn template() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&(WS_POPUP | WS_CAPTION).to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&0u16.to_le_bytes());
    for n in [0i16, 0, 100, 40] {
        v.extend_from_slice(&n.to_le_bytes());
    }
    v.extend_from_slice(&[0, 0, 0, 0]); // no menu, the default class
    v.extend_from_slice(&[b'T', 0, 0, 0]); // the caption "T"
    v
}

/// The dialog's style has WS_VISIBLE (GetWindowLongA(GWL_STYLE), as the Wine test reads it).
fn visible(ctx: &mut Context, dlg: HWND) -> bool {
    GetWindowLongA(ctx, dlg, -16) as u32 & WS_VISIBLE != 0
}

/// What the procedure saw: (message, wParam, the dialog visible then).
type Seen = Rc<RefCell<Vec<(u32, u32, bool)>>>;

fn dialog_box(
    ctx: &mut Context,
    proc_: impl Fn(&mut Context, HWND, u32, u32) -> u32 + 'static,
) -> (i32, Seen) {
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let s2 = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            let dlg = HWND::from_raw(a[0]);
            if matches!(a[1], WM_INITDIALOG | WM_TIMER | WM_USER | WM_COMMAND) {
                let v = visible(ctx, dlg);
                s2.borrow_mut().push((a[1], a[2], v));
            }
            ctx.cpu.regs.eax = proc_(ctx, dlg, a[1], a[2]);
        }))
    });
    crate::guest::write_bytes(&mut ctx.memory, TEMPLATE, &template());
    let r = DialogBoxIndirectParamA(
        ctx,
        0x40_0000,
        TEMPLATE,
        HWND::null(),
        Ptr::new(CALLBACK_4),
        0,
    );
    (r, seen)
}

/// dialog.c timer_message_dlg_proc: a timer set at WM_INITDIALOG and already due when the loop
/// starts is dispatched with the dialog still hidden (:2198); what its handler posts is
/// dispatched with the dialog shown (:2211), and so is the next timer (:2203).
#[test]
fn first_timer_sees_dialog_hidden() {
    in_own_process(
        concat!(module_path!(), "::first_timer_sees_dialog_hidden"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG", "real") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let count = Rc::new(RefCell::new(0));
            let (r, seen) = dialog_box(ctx, move |ctx, dlg, msg, wparam| match msg {
                WM_INITDIALOG => {
                    assert_ne!(SetTimer(ctx, dlg, crate::Uptr(1), 20, Ptr::new(0)).low(), 0);
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    0
                }
                WM_COMMAND if wparam & 0xffff == IDCANCEL => {
                    EndDialog(ctx, dlg, IDCANCEL as i32);
                    1
                }
                WM_TIMER if wparam == 1 => {
                    let first = *count.borrow() == 0;
                    *count.borrow_mut() += 1;
                    if first {
                        PostMessageA(ctx, dlg, WM_USER, 0, 0);
                    } else {
                        PostMessageA(ctx, dlg, WM_COMMAND, IDCANCEL, 0);
                    }
                    1
                }
                WM_USER => 1,
                _ => 0,
            });
            assert_eq!(r, IDCANCEL as i32);
            let seen = seen.borrow();
            let timers: Vec<bool> = seen
                .iter()
                .filter(|s| s.0 == WM_TIMER)
                .map(|s| s.2)
                .collect();
            assert!(!seen[0].2, "hidden at WM_INITDIALOG (:2182)");
            assert_eq!(timers.first(), Some(&false), "first timer: hidden (:2198)");
            assert_eq!(timers.get(1), Some(&true), "second timer: shown (:2203)");
            let user = seen.iter().find(|s| s.0 == WM_USER).copied();
            assert_eq!(user.map(|s| s.2), Some(true), "WM_USER: shown (:2211)");
        },
    );
}

/// delayFocusDlgWinProc: a message posted at WM_INITDIALOG is dispatched before the queue first
/// goes empty, so the dialog is still hidden then (dialog.c:1066).
#[test]
fn posted_message_sees_dialog_hidden() {
    in_own_process(
        concat!(module_path!(), "::posted_message_sees_dialog_hidden"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG", "real") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let (r, seen) = dialog_box(ctx, |ctx, dlg, msg, wparam| match msg {
                WM_INITDIALOG => {
                    PostMessageA(ctx, dlg, WM_USER, 0, 0);
                    0
                }
                WM_USER => {
                    PostMessageA(ctx, dlg, WM_COMMAND, IDCANCEL, 0);
                    1
                }
                WM_COMMAND if wparam & 0xffff == IDCANCEL => {
                    EndDialog(ctx, dlg, 7);
                    1
                }
                _ => 0,
            });
            assert_eq!(r, 7);
            let user = seen.borrow().iter().find(|s| s.0 == WM_USER).copied();
            assert_eq!(
                user.map(|s| s.2),
                Some(false),
                "hidden until the queue goes empty"
            );
        },
    );
}

/// A canvas dialog (THESEUS_DIALOG=real, no program window) with nothing posted is shown the
/// first time its queue goes empty, before its first WM_TIMER (here 200 ms off): the blank host
/// canvas's WM_PAINT must drain for that (issue 1913), or the timer would come first and see it
/// hidden, or never come (WM_PAINT outranks it). A watchdog aborts the child if the loop never
/// goes idle, so a regression fails, not hangs.
#[test]
fn canvas_dialog_shown_when_queue_empties() {
    in_own_process(
        concat!(module_path!(), "::canvas_dialog_shown_when_queue_empties"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { std::env::set_var("THESEUS_DIALOG", "real") };
            assert!(super::dialog_canvas::wanted());
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(30));
                eprintln!("canvas_dialog_shown_when_queue_empties: spun for 30 s, aborting");
                std::process::abort();
            });
            let mut ctx = context();
            let ctx = &mut ctx;
            let (r, seen) = dialog_box(ctx, |ctx, dlg, msg, _| match msg {
                WM_INITDIALOG => {
                    assert_ne!(
                        SetTimer(ctx, dlg, crate::Uptr(1), 200, Ptr::new(0)).low(),
                        0
                    );
                    0
                }
                WM_TIMER => {
                    EndDialog(ctx, dlg, 9);
                    1
                }
                _ => 0,
            });
            assert_eq!(r, 9);
            let seen = seen.borrow();
            assert!(!seen[0].2, "hidden at WM_INITDIALOG");
            let timer = seen.iter().find(|s| s.0 == WM_TIMER).copied();
            assert_eq!(
                timer.map(|s| s.2),
                Some(true),
                "shown when the queue emptied, before the first timer"
            );
        },
    );
}
