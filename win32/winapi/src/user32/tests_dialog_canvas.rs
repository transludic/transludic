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
    unsafe { std::env::set_var("THESEUS_DIALOG", "real") };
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
