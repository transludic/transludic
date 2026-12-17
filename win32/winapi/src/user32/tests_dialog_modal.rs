//! Modal dialogs (dlgmodal slice 2): DialogBoxIndirectParam runs the dialog's own procedure in a
//! modal loop until EndDialog, and returns EndDialog's result; the owner is disabled meanwhile.
//! The default since 2026-12-14 (headless, as these tests run, it is the strict auto-answer
//! mode); THESEUS_DIALOG=fake keeps the old answer (dialog.rs dialog_box). Expected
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
            unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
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
            unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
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
            unsafe { envvar::set_var("THESEUS_DIALOG_AUTO", "*:100") };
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

/// Strict mode (THESEUS_DIALOG_AUTO set, THESEUS_DIALOG not) with no rule for the dialog: a
/// dialog that ends itself through the loop (here a command posted at WM_INITDIALOG, as Wine's
/// conformance tests do) still runs to its EndDialog result; it isn't failed at its first show.
#[test]
fn strict_unanswered_dialog_may_end_itself() {
    in_own_process(
        concat!(module_path!(), "::strict_unanswered_dialog_may_end_itself"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { envvar::set_var("THESEUS_DIALOG_AUTO", "") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = install(HWND::null(), |ctx, dlg| {
                PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
            });
            assert_eq!(dialog_box(ctx, HWND::null()), 0x1001);
            let kinds: Vec<u32> = seen.borrow().iter().map(|s| s.0).collect();
            assert_eq!(kinds, vec![WM_INITDIALOG, WM_COMMAND]);
        },
    );
}

/// Strict mode with no rule: a dialog that never ends fails within AUTO_END_WITHIN_NS (-1,
/// DialogBox's failure), never a silent wait.
#[test]
fn strict_unanswered_dialog_fails() {
    in_own_process(
        concat!(module_path!(), "::strict_unanswered_dialog_fails"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { envvar::set_var("THESEUS_DIALOG_AUTO", "Other:100") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = install(HWND::null(), |_, _| {});
            assert_eq!(dialog_box(ctx, HWND::null()), -1);
            assert!(
                seen.borrow().iter().all(|s| s.0 != WM_COMMAND),
                "nothing clicked"
            );
        },
    );
}

/// THESEUS_DIALOG=fake, the explicit opt-out: the old answer, the default button's id, the
/// procedure never run (faked, logged).
#[test]
fn fake_is_still_answered() {
    in_own_process(concat!(module_path!(), "::fake_is_still_answered"), || {
        // SAFETY: in its own process (in_own_process), single-threaded here.
        unsafe { envvar::set_var("THESEUS_DIALOG", "fake") };
        let mut ctx = context();
        let ctx = &mut ctx;
        let seen = install(HWND::null(), |_, _| {});
        assert_eq!(dialog_box(ctx, HWND::null()), IDOK as i32);
        assert!(seen.borrow().is_empty());
    });
}

/// THE SWITCH's default (no THESEUS_DIALOG): the real loop. Headless (THESEUS_HEADLESS, as unit
/// tests run) it is the strict auto-answer mode: the procedure runs, and a dialog no rule answers
/// and that doesn't end itself fails (-1), never the made-up default id.
#[test]
fn default_is_real() {
    in_own_process(concat!(module_path!(), "::default_is_real"), || {
        // SAFETY: in its own process (in_own_process), single-threaded here.
        unsafe { envvar::remove_var("THESEUS_DIALOG") };
        unsafe { envvar::remove_var("THESEUS_DIALOG_AUTO") };
        assert!(matches!(
            super::dialog_modal::mode(),
            super::dialog_modal::Mode::Real { strict: true, .. }
        ));
        assert!(super::dialog_modal::real_loop());
        assert!(!super::dialog_canvas::wanted(), "headless: not drawn");
        unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
        assert!(super::dialog_canvas::wanted(), "THESEUS_DIALOG=real: drawn");
        unsafe { envvar::set_var("THESEUS_DIALOG", "fake") };
        assert_eq!(super::dialog_modal::mode(), super::dialog_modal::Mode::Fake);
        assert!(!super::dialog_modal::real_loop());
    });
}

/// An unattended run without THESEUS_HEADLESS (SDL's dummy video driver: every *_iter.sh and
/// smoke harness; THESEUS_UNATTENDED: the page under browser automation) gets the strict bounded
/// loop, never a wait for a click nobody makes; a player's run (none of them) gets the drawn one.
#[test]
fn unattended_is_strict() {
    in_own_process(concat!(module_path!(), "::unattended_is_strict"), || {
        let strict = || match super::dialog_modal::mode() {
            super::dialog_modal::Mode::Real { strict, .. } => strict,
            super::dialog_modal::Mode::Fake => panic!("fake"),
        };
        // SAFETY: in its own process (in_own_process), single-threaded here.
        unsafe {
            for k in [
                "THESEUS_DIALOG",
                "THESEUS_DIALOG_AUTO",
                "THESEUS_HEADLESS",
                "THESEUS_UNATTENDED",
            ] {
                envvar::remove_var(k);
            }
            std::env::remove_var("SDL_VIDEODRIVER");
        }
        assert!(!strict(), "a player's run: the drawn loop");
        assert!(super::dialog_canvas::wanted());
        unsafe { std::env::set_var("SDL_VIDEODRIVER", "dummy") };
        assert!(strict(), "SDL's dummy video driver: strict");
        assert!(!super::dialog_canvas::wanted());
        unsafe { std::env::set_var("SDL_VIDEODRIVER", "x11") };
        assert!(!strict());
        unsafe { envvar::set_var("THESEUS_UNATTENDED", "1") };
        assert!(strict(), "browser automation: strict");
        assert!(!super::dialog_canvas::wanted());
        unsafe { envvar::set_var("THESEUS_UNATTENDED", "0") };
        assert!(!strict());
        unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
        unsafe { envvar::set_var("THESEUS_UNATTENDED", "1") };
        assert!(!strict(), "THESEUS_DIALOG=real: the drawn loop, asked for");
    });
}

const WM_QUIT: u32 = 0x0012;
const WM_ENTERIDLE: u32 = 0x0121;
const PM_REMOVE: u32 = 1;

/// A dialog procedure from `f` (dialog, msg, wParam) for the dialog's messages; messages to
/// `owner` (a dialog of the same callback, once set) go to `on_owner` (msg, wParam, lParam).
fn install_raw(
    owner: Rc<std::cell::Cell<u32>>,
    f: impl Fn(&mut Context, HWND, u32, u32) -> u32 + 'static,
    on_owner: impl Fn(&mut Context, u32, u32, u32) + 'static,
) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            if owner.get() != 0 && a[0] == owner.get() {
                on_owner(ctx, a[1], a[2], a[3]);
                ctx.cpu.regs.eax = 0;
                return;
            }
            ctx.cpu.regs.eax = f(ctx, HWND::from_raw(a[0]), a[1], a[2]);
        }))
    });
}

/// A dialog destroyed in the loop (even after its EndDialog): DialogBox returns 0 (Wine:
/// DIALOG_DoDialogBox checks IsWindow after each dispatch, before DF_END: "return 0").
#[test]
fn destroyed_dialog_returns_zero() {
    in_own_process(
        concat!(module_path!(), "::destroyed_dialog_returns_zero"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
            let mut ctx = context();
            let ctx = &mut ctx;
            install_raw(
                Rc::default(),
                |ctx, dlg, msg, _w| match msg {
                    WM_INITDIALOG => {
                        PostMessageA(ctx, dlg, WM_COMMAND, 100, 0);
                        1
                    }
                    WM_COMMAND => {
                        EndDialog(ctx, dlg, 7);
                        DestroyWindow(ctx, dlg);
                        1
                    }
                    _ => 0,
                },
                |_, _, _, _| {},
            );
            assert_eq!(dialog_box(ctx, HWND::null()), 0);
        },
    );
}

/// WM_QUIT in the loop ends it with the dialog's result (its default id, IDOK, as no EndDialog
/// came) and is posted again for the program's own loop (Wine: DIALOG_DoDialogBox
/// PostQuitMessage(msg.wParam), break, retval = dlgInfo->idResult).
#[test]
fn quit_ends_loop_with_result() {
    in_own_process(
        concat!(module_path!(), "::quit_ends_loop_with_result"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
            let mut ctx = context();
            let ctx = &mut ctx;
            install_raw(
                Rc::default(),
                |ctx, _dlg, msg, _w| match msg {
                    WM_INITDIALOG => {
                        PostQuitMessage(ctx, 5);
                        1
                    }
                    _ => 0,
                },
                |_, _, _, _| {},
            );
            assert_eq!(dialog_box(ctx, HWND::null()), IDOK as i32);
            // (The reposted WM_QUIT comes after anything DestroyWindow queued.)
            let quit = (0..32).find_map(|_| {
                if !PeekMessageA(ctx, Ptr::new(STR), HWND::null(), 0, 0, PM_REMOVE) {
                    return None;
                }
                let m = Ptr::<MSG>::new(STR).read(&ctx.memory).unwrap();
                (m.message == WM_QUIT).then_some(m.wParam)
            });
            assert_eq!(quit, Some(5));
        },
    );
}

/// When the loop's queue is empty the owner gets WM_ENTERIDLE (MSGF_DIALOGBOX, the dialog)
/// (Wine: DIALOG_DoDialogBox, unless DS_NOIDLEMSG). Here the owner answers it by ending the
/// dialog; the auto-answer click (control 100) only gets the loop going.
#[test]
fn enteridle_goes_to_owner() {
    in_own_process(concat!(module_path!(), "::enteridle_goes_to_owner"), || {
        // SAFETY: in its own process (in_own_process), single-threaded here.
        unsafe { envvar::set_var("THESEUS_DIALOG_AUTO", "*:100") };
        let mut ctx = context();
        let ctx = &mut ctx;
        let idle: Rc<RefCell<Vec<(u32, u32)>>> = Rc::new(RefCell::new(Vec::new()));
        let i2 = idle.clone();
        let owner_cell: Rc<std::cell::Cell<u32>> = Rc::default();
        install_raw(
            owner_cell.clone(),
            |ctx, dlg, msg, w| match msg {
                WM_INITDIALOG => 1,
                WM_COMMAND if w & 0xffff == IDOK => {
                    EndDialog(ctx, dlg, 0x42);
                    1
                }
                _ => 0,
            },
            move |ctx, msg, w, l| {
                if msg == WM_ENTERIDLE {
                    i2.borrow_mut().push((w, l));
                    PostMessageA(ctx, HWND::from_raw(l), WM_COMMAND, IDOK, 0);
                }
            },
        );
        // The owner: a dialog of the same callback (its messages reach the test), the
        // stand-in CreateDialogParam makes without a template.
        let owner = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        assert!(!owner.is_null());
        owner_cell.set(owner.to_raw());
        assert_eq!(dialog_box(ctx, owner), 0x42);
        let idle = idle.borrow();
        assert!(!idle.is_empty());
        assert_eq!(idle[0].0, 0); // MSGF_DIALOGBOX
        assert_ne!(idle[0].1, 0); // the dialog
    });
}

/// How many WM_PAINTs the never-validating owner got.
type Paints = Rc<RefCell<u32>>;

const WM_PAINT: u32 = 0x000f;

/// An owner whose procedure returns 0 on WM_PAINT without BeginPaint/ValidateRect: its update
/// region stays, so WM_PAINT keeps coming and the modal loop's queue never goes empty. The dialog
/// procedure ends the dialog on WM_COMMAND (the command's id + 0x1000). A watchdog aborts the
/// child if the loop spins on (the old behaviour) so the red run fails instead of hanging.
fn never_drained_dialog(ctx: &mut Context) -> (i32, Paints) {
    super::dialog_modal::TEST_DEADLINE_NS.store(200_000_000, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(30));
        eprintln!("never_drained_dialog: the modal loop spun for 30 s, aborting");
        std::process::abort();
    });
    let owner = owner_window(ctx);
    SetWindowLongA(ctx, owner, -4, CALLBACK_4); // GWL_WNDPROC
    let paints: Paints = Rc::new(RefCell::new(0));
    let p2 = paints.clone();
    let owner_raw = owner.to_raw();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            if a[0] == owner_raw {
                if a[1] == WM_PAINT {
                    *p2.borrow_mut() += 1;
                }
                ctx.cpu.regs.eax = 0;
                return;
            }
            let dlg = HWND::from_raw(a[0]);
            ctx.cpu.regs.eax = match a[1] {
                WM_INITDIALOG => 1,
                WM_COMMAND => {
                    EndDialog(ctx, dlg, ((a[2] & 0xffff) + 0x1000) as i32);
                    1
                }
                _ => 0,
            };
        }))
    });
    assert!(InvalidateRect(ctx, owner, Ptr::new(0), false));
    let r = dialog_box(ctx, owner);
    (r, paints)
}

/// Strict mode with no rule and a queue that never goes empty (a never-validating owner): the
/// dialog is shown anyway after the deadline (logged faked), then fails like any unanswered one
/// (-1, a logged fatal), never a silent spin.
#[test]
fn strict_never_drained_queue_fails() {
    in_own_process(
        concat!(module_path!(), "::strict_never_drained_queue_fails"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { envvar::set_var("THESEUS_DIALOG_AUTO", "") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let (r, paints) = never_drained_dialog(ctx);
            assert_eq!(r, -1);
            assert!(*paints.borrow() > 1, "the owner's WM_PAINT kept coming");
        },
    );
}

/// THESEUS_DIALOG_AUTO's rule still answers a dialog whose queue never goes empty: shown after
/// the deadline, its button clicked, the procedure's own EndDialog result returned.
#[test]
fn auto_answer_never_drained_queue() {
    in_own_process(
        concat!(module_path!(), "::auto_answer_never_drained_queue"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { envvar::set_var("THESEUS_DIALOG_AUTO", "*:100") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let (r, paints) = never_drained_dialog(ctx);
            assert_eq!(r, 0x1064);
            assert!(*paints.borrow() > 1, "the owner's WM_PAINT kept coming");
        },
    );
}
