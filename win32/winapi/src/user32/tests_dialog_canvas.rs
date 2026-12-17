//! Modal dialogs drawn in the canvas (dlgmodal slice 4, dialog_canvas): under THE SWITCH's real
//! mode a message box is drawn over the canvas in the Windows 9x look, its push buttons click
//! (Wine: dlls/user32/button.c WM_LBUTTONDOWN/WM_LBUTTONUP), and a click or tap on the canvas
//! reaches the button under it. The tests drive the box through a WH_CBT hook's HCBT_ACTIVATE,
//! as Wine's dlls/user32/tests/dialog.c test_MessageBox does.

use runtime::Context;

use crate::{
    Ptr,
    test_util::{CALLBACK_3, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_8000;
const MB_OK: u32 = 0;
const MB_OKCANCEL: u32 = 1;
const MB_YESNO: u32 = 4;
const IDOK: u32 = 1;
const IDCANCEL: u32 = 2;
const IDNO: u32 = 7;
const WH_CBT: i32 = 5;
const HCBT_ACTIVATE: u32 = 5;
const WM_COMMAND: u32 = 0x0111;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
/// The message text's static control (Wine: dlls/user32/resources.h MSGBOX_IDTEXT).
const MSGBOX_IDTEXT: i32 = 0xffff;

fn context() -> Context {
    let ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x30_0000);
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

/// A WH_CBT hook that runs `press` on the message box when HCBT_ACTIVATE names it (Wine:
/// dlls/user32/tests/dialog.c msgbox_hook_proc).
fn with_hook(ctx: &mut Context, press: impl Fn(&mut Context, HWND) + 'static) {
    let press = std::rc::Rc::new(press);
    fn install(press: std::rc::Rc<dyn Fn(&mut Context, HWND)>) {
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
                install(press.clone());
                if addr == CALLBACK_3 {
                    let dlg = HWND::from_raw(a[1]);
                    if a[0] == HCBT_ACTIVATE && !GetDlgItem(ctx, dlg, MSGBOX_IDTEXT).is_null() {
                        press(ctx, dlg);
                    }
                    ctx.cpu.regs.eax = 0;
                }
            }))
        });
    }
    install(press);
    let tid = ctx.thread_id;
    assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid), 0);
}

/// SendDlgItemMessage's send: the item's handle, then SendMessage (Wine: dlls/user32/dialog.c
/// SendDlgItemMessageA).
fn click_msg(ctx: &mut Context, dlg: HWND, id: i32, msg: u32, w: u32, l: u32) -> u32 {
    let b = GetDlgItem(ctx, dlg, id);
    assert!(!b.is_null(), "no button {id}");
    SendMessageA(ctx, b, msg, w, l)
}

fn real() {
    // SAFETY: in its own process (in_own_process), single-threaded here.
    unsafe { envvar::set_var("THESEUS_DIALOG", "real") };
}

/// Wine: dlls/user32/tests/dialog.c test_MessageBox: WM_LBUTTONDOWN then WM_LBUTTONUP sent to
/// the Cancel button click it: the box answers IDCANCEL. (A posted IDOK afterwards ends a box
/// whose button didn't click.)
#[test]
fn button_click_answers() {
    in_own_process(concat!(module_path!(), "::button_click_answers"), || {
        real();
        let mut ctx = context();
        with_hook(&mut ctx, |ctx, dlg| {
            click_msg(ctx, dlg, IDCANCEL as i32, WM_LBUTTONDOWN, 0, 0);
            click_msg(ctx, dlg, IDCANCEL as i32, WM_LBUTTONUP, 0, 0);
            PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
        });
        assert_eq!(
            message_box(&mut ctx, "Text", "MSGBOX caption", MB_OKCANCEL),
            IDCANCEL
        );
    });
}

/// The same click headless, under THESEUS_DIALOG_AUTO without real (the strict auto-answer mode
/// tools/conformance.py runs dialog.c in): the program's own click still answers IDCANCEL (Wine:
/// dlls/user32/tests/dialog.c test_MessageBox, line 2356, sent with SendDlgItemMessageA as the
/// test's hook does; was IDOK: the button ignored it, and SendDlgItemMessageA was a stub).
#[test]
fn button_click_answers_headless() {
    in_own_process(
        concat!(module_path!(), "::button_click_answers_headless"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { envvar::set_var("THESEUS_DIALOG_AUTO", "") };
            let mut ctx = context();
            with_hook(&mut ctx, |ctx, dlg| {
                SendDlgItemMessageA(ctx, dlg, IDCANCEL as i32, WM_LBUTTONDOWN, 0, 0);
                SendDlgItemMessageA(ctx, dlg, IDCANCEL as i32, WM_LBUTTONUP, 0, 0);
                PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
            });
            assert_eq!(
                message_box(&mut ctx, "Text", "MSGBOX caption", MB_OKCANCEL),
                IDCANCEL
            );
        },
    );
}

/// Wine: button.c WM_LBUTTONUP: released outside the button's client area, no BN_CLICKED.
#[test]
fn release_outside_doesnt_click() {
    in_own_process(
        concat!(module_path!(), "::release_outside_doesnt_click"),
        || {
            real();
            let mut ctx = context();
            with_hook(&mut ctx, |ctx, dlg| {
                click_msg(ctx, dlg, IDCANCEL as i32, WM_LBUTTONDOWN, 0, 0);
                let out = 0x7fff_7fff; // (32767, 32767): outside
                click_msg(ctx, dlg, IDCANCEL as i32, WM_LBUTTONUP, 0, out);
                PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
            });
            assert_eq!(
                message_box(&mut ctx, "Text", "MSGBOX caption", MB_OKCANCEL),
                IDOK
            );
        },
    );
}

/// The button's rect on the canvas, where dialog_canvas draws it and hit-tests it.
fn on_canvas(ctx: &mut Context, dlg: HWND, id: i32) -> (i32, i32, i32, i32) {
    let b = GetDlgItem(ctx, dlg, id).to_raw();
    let r = super::dialog_canvas::control_on_canvas(dlg.to_raw(), b).unwrap();
    (r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// A tap on the canvas over the No button (the host's mouse messages, addressed to the host
/// window in canvas coordinates) clicks it: IDNO. A click outside the box first is dropped.
#[test]
fn canvas_tap_clicks_button() {
    in_own_process(
        concat!(module_path!(), "::canvas_tap_clicks_button"),
        || {
            real();
            let mut ctx = context();
            with_hook(&mut ctx, |ctx, dlg| {
                let host = HWND::from_raw(
                    state()
                        .window
                        .borrow()
                        .as_ref()
                        .unwrap()
                        .borrow()
                        .hwnd
                        .to_raw(),
                );
                let (x, y, w, h) = on_canvas(ctx, dlg, IDNO as i32);
                let at = ((y + h / 2) as u32) << 16 | (x + w / 2) as u32;
                PostMessageA(ctx, host, WM_LBUTTONDOWN, 1, 1 << 16 | 1);
                PostMessageA(ctx, host, WM_LBUTTONUP, 0, 1 << 16 | 1);
                PostMessageA(ctx, host, WM_LBUTTONDOWN, 1, at);
                PostMessageA(ctx, host, WM_LBUTTONUP, 0, at);
                PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
            });
            assert_eq!(message_box(&mut ctx, "Quit?", "Question", MB_YESNO), IDNO);
        },
    );
}

fn pixel(frame: &(u32, u32, Vec<u8>), x: i32, y: i32) -> u32 {
    let i = ((y as u32 * frame.0 + x as u32) * 4) as usize;
    let p = &frame.2[i..i + 3];
    p[0] as u32 | (p[1] as u32) << 8 | (p[2] as u32) << 16
}

/// The box is drawn over the canvas in the system colours (Windows 9x): the caption bar
/// COLOR_ACTIVECAPTION, the client area COLOR_3DFACE, the default button's outer line
/// COLOR_WINDOWFRAME, the frame's outer top-left line COLOR_3DLIGHT; the canvas around it is
/// the desktop (COLOR_BACKGROUND) before the program's own window.
#[test]
fn box_drawn_in_system_colours() {
    in_own_process(
        concat!(module_path!(), "::box_drawn_in_system_colours"),
        || {
            real();
            let mut ctx = context();
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let s = seen.clone();
            with_hook(&mut ctx, move |ctx, dlg| {
                // (Drawn when the loop first goes idle: the close comes after.)
                let at = super::dialog_canvas::origin(dlg.to_raw()).unwrap();
                let (bx, by, _, _) = on_canvas(ctx, dlg, IDOK as i32);
                s.borrow_mut().push((at.left, at.top, at.right, bx, by));
                PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
            });
            assert_eq!(message_box(&mut ctx, "Drawn", "Caption", MB_OK), IDOK);
            let (l, t, r, bx, by) = seen.borrow()[0];
            let f = super::dialog_canvas::LAST_FRAME.lock().unwrap().clone();
            assert!(f.0 > 0, "nothing presented");
            let mut col = |i: i32| GetSysColor(&mut ctx, i) & 0xff_ffff;
            // (The last frame is the desktop again after the box ended: the box's frames are
            // checked through the frame before it, kept by the hook below.)
            assert_eq!(pixel(&f, 1, 1), col(1), "desktop");
            let shot = super::dialog_canvas::SHOWN_FRAME.lock().unwrap().clone();
            assert!(
                shot.0 > 0 && l >= 0 && t >= 0 && (r as u32) < shot.0,
                "shown frame {}x{}, box at {l},{t}..{r}, button at {bx},{by}",
                shot.0,
                shot.1
            );
            assert_eq!(pixel(&shot, (l + r) / 2, t + 10), col(2), "caption bar");
            assert_eq!(pixel(&shot, l, t), col(22), "frame's outer line");
            assert_eq!(pixel(&shot, bx, by), col(6), "default button's outer line");
            assert_eq!(pixel(&shot, bx - 2, by), col(15), "client area");
            assert_eq!(pixel(&shot, 1, 1), col(1), "desktop around the box");
        },
    );
}

const HCBT_SYSCOMMAND: u32 = 8;
const WM_SYSCOMMAND: u32 = 0x0112;
const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const SC_SIZE: u32 = 0xf000;
const SC_CLOSE: u32 = 0xf060;
const VK_SPACE: u32 = 0x20;

/// A WH_CBT hook running `f(ctx, code, wParam, lParam)`, its result the hook's.
fn with_cbt(ctx: &mut Context, f: impl Fn(&mut Context, u32, u32, u32) -> u32 + 'static) {
    let f = std::rc::Rc::new(f);
    fn install(f: std::rc::Rc<dyn Fn(&mut Context, u32, u32, u32) -> u32>) {
        ON_CALLBACK.with(|cb| {
            *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
                install(f.clone());
                if addr == CALLBACK_3 {
                    ctx.cpu.regs.eax = f(ctx, a[0], a[1], a[2]);
                }
            }))
        });
    }
    install(f);
    let tid = ctx.thread_id;
    assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid), 0);
}

fn host(_ctx: &mut Context) -> HWND {
    HWND::from_raw(
        state()
            .window
            .borrow()
            .as_ref()
            .unwrap()
            .borrow()
            .hwnd
            .to_raw(),
    )
}

fn is_box(ctx: &mut Context, dlg: HWND) -> bool {
    !GetDlgItem(ctx, dlg, MSGBOX_IDTEXT).is_null()
}

/// A dialog's MessageBox runs over it: when the inner box ends, the outer one is drawn again
/// and the canvas's taps reach its buttons (its modal loop waits on them).
#[test]
fn nested_box_returns_to_outer() {
    in_own_process(
        concat!(module_path!(), "::nested_box_returns_to_outer"),
        || {
            real();
            let mut ctx = context();
            let outer = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let seen = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let (o, s2) = (outer.clone(), seen.clone());
            with_cbt(&mut ctx, move |ctx, code, w, _| {
                let dlg = HWND::from_raw(w);
                if code == HCBT_ACTIVATE && is_box(ctx, dlg) {
                    if o.get() == 0 {
                        // (The outer box: a system command its DefWindowProc hooks, below.)
                        o.set(w);
                        PostMessageA(ctx, dlg, WM_SYSCOMMAND, SC_SIZE, 0);
                    } else if w != o.get() {
                        // (The inner box. The outer one is activated again when it ends.)
                        PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
                    }
                    return 0;
                }
                if code == HCBT_SYSCOMMAND && o.get() != 0 && s2.get() == 0 {
                    assert_eq!(message_box(ctx, "Inner", "Inner", MB_OK), IDOK);
                    let out = HWND::from_raw(o.get());
                    let at = super::dialog_canvas::origin(o.get()).unwrap();
                    let f = super::dialog_canvas::LAST_FRAME.lock().unwrap().clone();
                    s2.set(pixel(&f, at.left + 5, at.top + 10));
                    let (x, y, bw, bh) = on_canvas(ctx, out, IDNO as i32);
                    let p = ((y + bh / 2) as u32) << 16 | (x + bw / 2) as u32;
                    let h = host(ctx);
                    PostMessageA(ctx, h, WM_LBUTTONDOWN, 1, p);
                    PostMessageA(ctx, h, WM_LBUTTONUP, 0, p);
                    PostMessageA(ctx, out, WM_COMMAND, IDOK, 0);
                    return 1;
                }
                0
            });
            assert_eq!(message_box(&mut ctx, "Quit?", "Question", MB_YESNO), IDNO);
            let caption = GetSysColor(&mut ctx, 2) & 0xff_ffff;
            assert_eq!(seen.get(), caption, "outer box drawn after the inner one");
        },
    );
}

fn gdi_objects() -> usize {
    crate::gdi32::lock().objects.iter().count()
}

/// Redrawing the overlay leaves no GDI objects behind: a second box leaves the count as the
/// first left it.
#[test]
fn redraw_keeps_handle_count() {
    in_own_process(
        concat!(module_path!(), "::redraw_keeps_handle_count"),
        || {
            real();
            let mut ctx = context();
            with_hook(&mut ctx, |ctx, dlg| {
                // (Several redraws: each message dirties the overlay.)
                for _ in 0..4 {
                    PostMessageA(ctx, dlg, 0x0400, 0, 0);
                }
                PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
            });
            assert_eq!(message_box(&mut ctx, "One", "C", MB_OK), IDOK);
            let n = gdi_objects();
            assert_eq!(message_box(&mut ctx, "Two", "C", MB_OK), IDOK);
            assert_eq!(gdi_objects(), n);
        },
    );
}

/// Wine: dlls/win32u/defwnd.c handle_sys_command SC_CLOSE sends WM_CLOSE, which DefDlgProc
/// makes IDCANCEL; the close box on the canvas does the same.
#[test]
fn close_answers_cancel() {
    in_own_process(concat!(module_path!(), "::close_answers_cancel"), || {
        real();
        let mut ctx = context();
        // (The fallback IDOK is posted by the WH_CBT hook when a later SC_SIZE reaches
        // DefWindowProc: after the IDCANCEL WM_CLOSE posts.)
        let close = |post_close: bool| {
            move |ctx: &mut Context, code: u32, w: u32, _: u32| {
                let dlg = HWND::from_raw(w);
                if code == HCBT_ACTIVATE && is_box(ctx, dlg) {
                    if post_close {
                        PostMessageA(ctx, dlg, WM_SYSCOMMAND, SC_CLOSE, 0);
                    } else {
                        let at = super::dialog_canvas::origin(w).unwrap();
                        let c = super::dialog_canvas::close_box(&at);
                        let p = (((c.top + c.bottom) / 2) as u32) << 16
                            | ((c.left + c.right) / 2) as u32;
                        let h = host(ctx);
                        PostMessageA(ctx, h, WM_LBUTTONDOWN, 1, p);
                        PostMessageA(ctx, h, WM_LBUTTONUP, 0, p);
                    }
                    PostMessageA(ctx, dlg, WM_SYSCOMMAND, SC_SIZE, 0);
                } else if code == HCBT_SYSCOMMAND && w == SC_SIZE {
                    let dlg = GetActiveWindow(ctx);
                    PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
                    return 1;
                }
                0
            }
        };
        with_cbt(&mut ctx, close(true));
        assert_eq!(message_box(&mut ctx, "T", "C", MB_OKCANCEL), IDCANCEL);
        with_cbt(&mut ctx, close(false));
        assert_eq!(message_box(&mut ctx, "T", "C", MB_OKCANCEL), IDCANCEL);
    });
}

/// Wine: button.c WM_KEYDOWN/WM_KEYUP VK_SPACE: the Space key clicks the button.
#[test]
fn space_clicks_button() {
    in_own_process(concat!(module_path!(), "::space_clicks_button"), || {
        real();
        let mut ctx = context();
        with_hook(&mut ctx, |ctx, dlg| {
            click_msg(ctx, dlg, IDCANCEL as i32, WM_KEYDOWN, VK_SPACE, 0);
            click_msg(ctx, dlg, IDCANCEL as i32, WM_KEYUP, VK_SPACE, 0);
            PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
        });
        assert_eq!(message_box(&mut ctx, "T", "C", MB_OKCANCEL), IDCANCEL);
    });
}

/// The host's MSG at canvas point (x, y).
fn host_msg(ctx: &mut Context, message: u32, x: i32, y: i32) -> MSG {
    let h = host(ctx).to_raw();
    let mut b = Vec::new();
    for v in [h, message, 0, (y as u32) << 16 | x as u32 & 0xffff, 0, 0, 0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    crate::guest::write_bytes(&mut ctx.memory, STR, &b);
    Ptr::<MSG>::new(STR).read(&ctx.memory).unwrap()
}

fn routed(ctx: &mut Context, dlg: u32, m: &MSG) -> (u32, i32, i32) {
    match super::dialog_canvas::route(ctx, dlg, m) {
        super::dialog_canvas::Route::Retarget(o) => (
            o.hwnd.to_raw(),
            (o.lParam & 0xffff) as i16 as i32,
            (o.lParam >> 16) as i16 as i32,
        ),
        _ => panic!("not routed"),
    }
}

/// Clicks on the canvas: a group box lets them through (Wine: button.c WM_NCHITTEST
/// HTTRANSPARENT) to the button under it, the dialog body gets its client coordinates, and so
/// does the dialog when it has the capture.
#[test]
fn route_group_box_body_capture() {
    in_own_process(
        concat!(module_path!(), "::route_group_box_body_capture"),
        || {
            real();
            let mut ctx = context();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(|ctx: &mut Context, _, _| {
                    ctx.cpu.regs.eax = 0;
                }))
            });
            const BS_GROUPBOX: u32 = 7;
            let items: &[super::tests_dialog_create::Item] = &[
                (0x5000_0000 | BS_GROUPBOX, 2, 2, 96, 44, 200, 0x80, "Group"),
                (0x5001_0000, 10, 16, 40, 16, 100, 0x80, "OK"),
            ];
            let t =
                super::tests_dialog_create::template(0x8000_0000 | 0x00c0_0000 | 0x80, "T", items);
            const TEMPLATE: u32 = 0x1_9000;
            crate::guest::write_bytes(&mut ctx.memory, TEMPLATE, &t);
            super::dialog_canvas::ensure_canvas();
            let dlg = CreateDialogIndirectParamA(
                &mut ctx,
                0x40_0000,
                TEMPLATE,
                HWND::null(),
                Ptr::new(crate::test_util::CALLBACK_4),
                0,
            );
            assert!(!dlg.is_null());
            let d = dlg.to_raw();
            super::dialog_canvas::begin(&mut ctx, d);
            let b = GetDlgItem(&mut ctx, dlg, 100).to_raw();
            let (x, y, w, h) = on_canvas(&mut ctx, dlg, 100);
            let m = host_msg(&mut ctx, WM_LBUTTONDOWN, x + w / 2, y + h / 2);
            assert_eq!(
                routed(&mut ctx, d, &m),
                (b, w / 2, h / 2),
                "button under the group box"
            );
            // (A point left of the button, inside the group box: the dialog's client area.)
            let in_client = super::wnd::get_rect(HWND::from_raw(b)).unwrap();
            let m = host_msg(&mut ctx, WM_LBUTTONDOWN, x - 3, y + 1);
            let want = (d, in_client.left - 3, in_client.top + 1);
            assert_eq!(routed(&mut ctx, d, &m), want, "dialog body");
            SetCapture(&mut ctx, dlg);
            assert_eq!(routed(&mut ctx, d, &m), want, "dialog with the capture");
            ReleaseCapture(&mut ctx);
            super::dialog_canvas::end(&mut ctx, d);
        },
    );
}

/// A message box before the program has a window (the blank canvas, ensure_canvas): the
/// modal loop's queue goes empty, so an idle iteration dispatches nothing and waits. The
/// canvas's WM_PAINT is validated by its one dispatch (it has no window procedure: Windows'
/// DefWindowProc WM_PAINT validates; was dropped unvalidated, so PeekMessage returned it again
/// forever, a busy loop logging "DispatchMessage to 0x1: no window" each time; issue 1913).
#[test]
fn idle_modal_loop_dispatches_nothing() {
    in_own_process(
        concat!(module_path!(), "::idle_modal_loop_dispatches_nothing"),
        || {
            real();
            let mut ctx = context();
            assert!(state().window.borrow().is_none());
            with_hook(&mut ctx, |ctx, dlg| {
                const MSGP: u32 = 0x1_a000;
                const PM_REMOVE: u32 = 1;
                let mut taken = Vec::new();
                while PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE) {
                    let m = ctx.memory.read::<MSG>(MSGP);
                    taken.push((m.hwnd.to_raw(), m.message));
                    assert!(taken.len() < 50, "the queue never goes empty: {taken:x?}");
                    if m.hwnd.to_raw() == 1 || !IsDialogMessageA(ctx, dlg, Ptr::new(MSGP)) {
                        DispatchMessageA(ctx, Ptr::new(MSGP));
                    }
                }
                // Idle: nothing more to take.
                assert!(!PeekMessageA(
                    ctx,
                    Ptr::new(MSGP),
                    HWND::null(),
                    0,
                    0,
                    PM_REMOVE
                ));
                PostMessageA(ctx, dlg, WM_COMMAND, IDOK, 0);
            });
            assert_eq!(message_box(&mut ctx, "Text", "Caption", MB_OK), IDOK);
        },
    );
}
