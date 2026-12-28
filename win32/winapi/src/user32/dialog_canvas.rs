// provenance-default: wine-informed (own structure, 2026-12-13 dlgmodal slice 4; push button mouse behaviour from Wine's dlls/user32/button.c ButtonWndProc_common WM_LBUTTONDOWN/WM_LBUTTONUP/WM_CAPTURECHANGED; the 9x look from the system colours)
//! Modal dialogs drawn in the canvas (dlgmodal slice 4, user decision 2026-12-13: a real
//! MessageBox/DialogBox is an in-canvas Windows 9x-style modal dialog whose buttons work by click
//! and by tap). Only under THE SWITCH's real mode for a player (the default; not headless, not
//! THESEUS_DIALOG=fake: dialog_modal::drawn): switched off nothing here runs.
//!
//! While dialog_modal's loop runs a dialog, the canvas shows an overlay: the host window's
//! pixels with the dialog drawn over them (its 3D frame, caption bar, push buttons and static
//! text). The overlay is a copy, so the program's own pixels stay untouched and show again when
//! the dialog ends. The host's mouse and key messages (addressed to the host window) are
//! re-addressed to the dialog's control under the pointer and to the focus (`route`); a click
//! outside the dialog is dropped, as a disabled owner gets none.
//!
//! Where we do less than Windows (faked!): controls are drawn here, not by their own WM_PAINT
//! (button.c/static.c's painting isn't ported); only push buttons and static text are drawn
//! (other controls are a face-coloured box, group boxes an etched frame); a program whose
//! DirectDraw primary or Direct3D device covers the window gets the dialog drawn over the
//! window's GDI pixels (or the desktop colour), not over its last DirectDraw/Direct3D frame,
//! and in the browser the page may keep its GL canvas over it.

use std::collections::BTreeSet;
use std::sync::Mutex;

use runtime::Context;

use super::{HWND, MSG};
use crate::{Ptr, RECT};

const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WM_KEYFIRST: u32 = 0x0100;
const WM_KEYLAST: u32 = 0x0109;
const WM_MOUSEFIRST: u32 = 0x0200;
const WM_MOUSELAST: u32 = 0x020d;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_SYSCOMMAND: u32 = 0x0112;
const SC_CLOSE: u32 = 0xf060;
const VK_SPACE: u32 = 0x20;
const BS_GROUPBOX: u32 = 7;
const DT_CALCRECT: u32 = 0x400;
const WM_COMMAND: u32 = 0x0111;
const BN_CLICKED: u32 = 0;
const BS_TYPEMASK: u32 = 0x0f;
const BS_PUSHBUTTON: u32 = 0;
const BS_DEFPUSHBUTTON: u32 = 1;
const SS_TYPEMASK: u32 = 0x1f;
const SS_CENTER: u32 = 1;
const SS_RIGHT: u32 = 2;
const SS_NOPREFIX: u32 = 0x80;

// System colours (GetSysColor indices).
const COLOR_BACKGROUND: i32 = 1;
const COLOR_ACTIVECAPTION: i32 = 2;
const COLOR_WINDOWFRAME: i32 = 6;
const COLOR_CAPTIONTEXT: i32 = 9;
const COLOR_3DFACE: i32 = 15;
const COLOR_3DSHADOW: i32 = 16;
const COLOR_BTNTEXT: i32 = 18;
const COLOR_3DHILIGHT: i32 = 20;
const COLOR_3DDKSHADOW: i32 = 21;
const COLOR_3DLIGHT: i32 = 22;

const DT_CENTER: u32 = 0x1;
const DT_RIGHT: u32 = 0x2;
const DT_VCENTER: u32 = 0x4;
const DT_WORDBREAK: u32 = 0x10;
const DT_SINGLELINE: u32 = 0x20;
const DT_NOPREFIX: u32 = 0x800;
const TRANSPARENT: i32 = 1;

/// The caption bar's height (Windows 9x: SM_CYCAPTION less its 1-pixel border) and the
/// dialog frame's width (SM_CXDLGFRAME).
const CAPTION: i32 = 18;
const FRAME: i32 = 3;

/// The dialogs the canvas shows, bottom first (a dialog's MessageBox runs its own modal loop
/// over it: the outer one stays drawn and takes the input again when the inner one ends; none:
/// the host window's pixels as they are), and whether the overlay must be drawn again.
static SHOWN: Mutex<(Vec<u32>, bool)> = Mutex::new((Vec::new(), false));
/// Push buttons held down by the mouse (Wine: button.c's BUTTON_BTNPRESSED state bit).
static PRESSED: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

/// The last overlay presented (width, height, RGBA top-down), for the tests.
#[cfg(test)]
pub(crate) static LAST_FRAME: Mutex<(u32, u32, Vec<u8>)> = Mutex::new((0, 0, Vec::new()));
/// The last overlay presented with a dialog on it, for the tests.
#[cfg(test)]
pub(crate) static SHOWN_FRAME: Mutex<(u32, u32, Vec<u8>)> = Mutex::new((0, 0, Vec::new()));

/// The topmost dialog the canvas shows: the one whose modal loop runs.
fn shown() -> Option<u32> {
    SHOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .0
        .last()
        .copied()
}

/// The overlay is out of date: drawn again when the modal loop next goes idle.
pub(crate) fn dirty() {
    let mut s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    if !s.0.is_empty() {
        s.1 = true;
    }
}

/// Whether `hwnd` is a dialog currently shown by `dialog_canvas` or a descendant control of one,
/// so standard control painting does not scribble into the program's own host window pixels.
pub(crate) fn owns_control(hwnd: u32) -> bool {
    let shown: Vec<u32> = {
        let s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        if s.0.is_empty() {
            return false;
        }
        s.0.clone()
    };
    let mut cur = hwnd;
    for _ in 0..32 {
        if shown.contains(&cur) {
            return true;
        }
        let Some(parent) = super::wnd::with_window(HWND::from_raw(cur), |w| w.parent) else {
            break;
        };
        if parent == 0 || parent == cur {
            break;
        }
        cur = parent;
    }
    false
}

#[cfg(test)]
pub(super) fn is_dirty_for_test() -> bool {
    SHOWN.lock().unwrap_or_else(|e| e.into_inner()).1
}

/// Whether the dialogs are drawn in the canvas: THE SWITCH's real mode for a player, not its
/// headless auto-answer-only mode (dialog_modal::drawn). Cheap: no rule parsing (DefWindowProc
/// asks on every button click).
pub(crate) fn wanted() -> bool {
    super::dialog_modal::drawn()
}

/// A modal dialog is about to be made: with no host window yet (a message box before the
/// program's window) a blank canvas is made to show it on, the desktop's colour.
pub(crate) fn ensure_canvas() {
    if super::lock().window.is_none() {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "a dialog shown before the program's window: drawn on a blank 640x480 canvas (the desktop), which the program's first window then takes"
        );
        super::window::create_host_window("", 640, 480);
    }
}

/// The modal loop shows `dlg`: the canvas draws it from now on.
pub(crate) fn begin(ctx: &mut Context, dlg: u32) {
    ensure_canvas();
    {
        let mut s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        s.0.retain(|&d| d != dlg);
        s.0.push(dlg);
        s.1 = true;
    }
    if super::window::gdi_hidden_now() {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "a modal dialog over a DirectDraw primary or Direct3D device: drawn over the window's GDI pixels (or the desktop colour), not over the program's last DirectDraw/Direct3D frame; in the browser the page may keep showing its GL canvas, hiding the dialog"
        );
    }
    crate::faked::faked!(
        kind: "differs",
        "user32",
        "a modal dialog drawn in the canvas: its frame and controls are drawn by user32's overlay, not by their own WM_NCPAINT/WM_PAINT (button.c/static.c painting not ported); only push buttons and static text are drawn"
    );
    paint_if_dirty(ctx);
}

/// The modal loop ended: the dialog under it (whose loop runs again) is drawn again; with none,
/// the canvas shows the host window's own pixels again, and the window is repainted (what the
/// dialog covered).
pub(crate) fn end(ctx: &mut Context, dlg: u32) {
    let under = {
        let mut s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        if !s.0.contains(&dlg) {
            return;
        }
        s.0.retain(|&d| d != dlg);
        s.1 = !s.0.is_empty();
        !s.0.is_empty()
    };
    PRESSED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    if under {
        paint_if_dirty(ctx);
        return;
    }
    let Some((hwnd, has_pixels)) = super::lock()
        .window
        .as_ref()
        .map(|h| (h.hwnd.to_raw(), h.pixels.is_some()))
    else {
        return;
    };
    if has_pixels {
        super::window::flush_host_window(ctx);
    } else {
        // (Nothing drawn by the program yet: the bare desktop.)
        present(ctx, &[]);
    }
    super::paint::invalidate_all(hwnd);
}

/// Draw the overlay if it is out of date (the modal loop calls this when its queue goes empty).
pub(crate) fn paint_if_dirty(ctx: &mut Context) {
    let dlgs = {
        let mut s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        if !s.1 || s.0.is_empty() {
            return;
        }
        s.1 = false;
        s.0.clone()
    };
    let dlgs: Vec<u32> = dlgs
        .into_iter()
        .filter(|&d| super::wnd::is_window(d))
        .collect();
    if !dlgs.is_empty() {
        present(ctx, &dlgs);
    }
}

/// The canvas's size.
fn canvas() -> Option<(u32, u32)> {
    super::lock().window.as_ref().map(|h| (h.width, h.height))
}

/// Where the dialog's window rect sits on the canvas: its rect less the host window's origin,
/// centred instead when that doesn't fit (a dialog centred on a screen larger than the canvas,
/// or on the blank canvas). Both drawing and hit-testing use it.
pub(crate) fn origin(dlg: u32) -> Option<RECT> {
    let r = super::wnd::get_rect(HWND::from_raw(dlg))?;
    let (cw, ch) = canvas()?;
    let (cw, ch) = (cw as i32, ch as i32);
    let (hx, hy) = {
        let st = super::lock();
        let h = st.window.as_ref()?;
        if h.hwnd.to_raw() == 1 {
            (i32::MIN, i32::MIN) // (the blank canvas: always centred)
        } else {
            (h.x, h.y)
        }
    };
    let w = r.right.saturating_sub(r.left).max(1);
    let h = r.bottom.saturating_sub(r.top).max(1);
    let place = |at: i32, host: i32, size: i32, canvas: i32| {
        let x = at.saturating_sub(host);
        if host == i32::MIN || x < 0 || x.saturating_add(size) > canvas {
            (canvas.saturating_sub(size) >> 1).max(0)
        } else {
            x
        }
    };
    let x = place(r.left, hx, w, cw);
    let y = place(r.top, hy, h, ch);
    Some(RECT {
        left: x,
        top: y,
        right: x.saturating_add(w),
        bottom: y.saturating_add(h),
    })
}

/// A control's rect on the canvas: its rect in the dialog's client area, moved by the dialog's
/// client origin on the canvas.
fn child_on_canvas(dlg: u32, at: &RECT, child: u32) -> Option<RECT> {
    let client = super::wnd::client_rect_in_parent(dlg)?;
    let win = super::wnd::get_rect(HWND::from_raw(dlg))?;
    let r = super::wnd::get_rect(HWND::from_raw(child))?;
    let dx = at.left.saturating_add(client.left.saturating_sub(win.left));
    let dy = at.top.saturating_add(client.top.saturating_sub(win.top));
    Some(RECT {
        left: r.left.saturating_add(dx),
        top: r.top.saturating_add(dy),
        right: r.right.saturating_add(dx),
        bottom: r.bottom.saturating_add(dy),
    })
}

/// Where a window's client area starts on the canvas: the dialog's (its client origin, past
/// the frame and caption) or one of its controls'.
fn client_origin(dlg: u32, at: &RECT, hwnd: u32) -> Option<(i32, i32)> {
    if hwnd == dlg {
        let client = super::wnd::client_rect_in_parent(dlg)?;
        let win = super::wnd::get_rect(HWND::from_raw(dlg))?;
        return Some((
            at.left.saturating_add(client.left.saturating_sub(win.left)),
            at.top.saturating_add(client.top.saturating_sub(win.top)),
        ));
    }
    child_on_canvas(dlg, at, hwnd).map(|r| (r.left, r.top))
}

/// The caption bar of a dialog placed at `at` on the canvas.
fn caption_bar(at: &RECT) -> RECT {
    rect(
        at.left.saturating_add(FRAME),
        at.top.saturating_add(FRAME),
        at.right.saturating_sub(FRAME),
        at.top.saturating_add(FRAME + CAPTION),
    )
}

/// The close box on a dialog's caption bar: a 16x14 button at the bar's right end.
pub(crate) fn close_box(at: &RECT) -> RECT {
    let bar = caption_bar(at);
    let bx = bar.right.saturating_sub(18);
    let by = bar.top.saturating_add(2);
    rect(bx, by, bx.saturating_add(16), by.saturating_add(14))
}

/// Whether a control lets the mouse through to what is under it: a group box (Wine:
/// dlls/user32/button.c ButtonWndProc_common WM_NCHITTEST: HTTRANSPARENT for BS_GROUPBOX).
fn transparent(c: u32) -> bool {
    style_of(c) & BS_TYPEMASK == BS_GROUPBOX
        && super::wnd::class_name_of(c).is_some_and(|n| n.eq_ignore_ascii_case("button"))
}

/// A control's rect on the canvas (what `route` hit-tests and the overlay draws).
pub(crate) fn control_on_canvas(dlg: u32, child: u32) -> Option<RECT> {
    child_on_canvas(dlg, &origin(dlg)?, child)
}

fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn style_of(hwnd: u32) -> u32 {
    super::wnd::with_window(HWND::from_raw(hwnd), |w| w.style).unwrap_or(0)
}

/// The visible children of the dialog, top first.
fn controls(dlg: u32) -> Vec<u32> {
    super::wnd::children(dlg)
        .into_iter()
        .filter(|&c| style_of(c) & WS_VISIBLE != 0)
        .collect()
}

/// What the modal loop does with a message it took from the queue.
pub(crate) enum Route {
    /// Dispatch it as it is.
    Keep,
    /// Dispatch it re-addressed (written back to the MSG).
    Retarget(MSG),
    /// A click outside the dialog: dropped.
    Drop,
}

/// Re-address the host's input while the canvas shows `dlg`: mouse messages to the control
/// under the pointer (in its client coordinates; the mouse's capture first), outside the
/// dialog dropped; keys to the focus (or the dialog). Messages for other windows are kept.
pub(crate) fn route(ctx: &mut Context, dlg: u32, m: &MSG) -> Route {
    if shown() != Some(dlg) {
        return Route::Keep;
    }
    let host = super::lock().window.as_ref().map(|h| h.hwnd.to_raw());
    if host != Some(m.hwnd.to_raw()) || m.hwnd.to_raw() == dlg {
        return Route::Keep;
    }
    crate::faked::faked!(
        kind: "differs",
        "user32",
        "a dialog in the canvas: the host window's mouse and key messages are re-addressed to the dialog's control under the pointer and to the focus (no per-window hit testing for the canvas)"
    );
    if (WM_KEYFIRST..=WM_KEYLAST).contains(&m.message) {
        let focus = super::GetFocus(ctx).to_raw();
        let to = if focus != 0 && super::wnd::root_window(focus) == dlg {
            focus
        } else {
            dlg
        };
        let mut out = *m;
        out.hwnd = HWND::from_raw(to);
        return Route::Retarget(out);
    }
    if !(WM_MOUSEFIRST..=WM_MOUSELAST).contains(&m.message) {
        return Route::Keep;
    }
    let (x, y) = (
        (m.lParam & 0xffff) as u16 as i16 as i32,
        (m.lParam >> 16) as u16 as i16 as i32,
    );
    let Some(at) = origin(dlg) else {
        return Route::Keep;
    };
    let capture = super::GetCapture(ctx).to_raw();
    let to = if capture != 0 && super::wnd::root_window(capture) == dlg {
        capture
    } else if contains(&at, x, y) {
        if style_of(dlg) & WS_CAPTION == WS_CAPTION && contains(&close_box(&at), x, y) {
            // The close box: released on it, WM_SYSCOMMAND SC_CLOSE (Wine: dlls/win32u/defwnd.c
            // handle_nc_lbutton_down HTCLOSE -> track_close_button; handle_sys_command SC_CLOSE
            // then sends WM_CLOSE, which DefDlgProc makes IDCANCEL: dlls/user32/defdlg.c).
            if m.message != WM_LBUTTONUP {
                return Route::Drop;
            }
            let mut out = *m;
            out.hwnd = HWND::from_raw(dlg);
            out.message = WM_SYSCOMMAND;
            out.wParam = SC_CLOSE;
            return Route::Retarget(out);
        }
        controls(dlg)
            .into_iter()
            .find(|&c| {
                style_of(c) & WS_DISABLED == 0
                    && !transparent(c)
                    && child_on_canvas(dlg, &at, c).is_some_and(|r| contains(&r, x, y))
            })
            .unwrap_or(dlg)
    } else {
        return Route::Drop;
    };
    // (In the client coordinates of the window it goes to: the dialog's own past its frame.)
    let Some(origin) = client_origin(dlg, &at, to) else {
        return Route::Drop;
    };
    let (cx, cy) = (x.saturating_sub(origin.0), y.saturating_sub(origin.1));
    let mut out = *m;
    out.hwnd = HWND::from_raw(to);
    out.lParam = (cy as u16 as u32) << 16 | cx as u16 as u32;
    Route::Retarget(out)
}

/// A push button's mouse and Space key handling, for a button of a dialog under THE SWITCH's
/// real loop, drawn in the canvas or not (dialog_modal::real_loop: a program's own click, as
/// Wine's msgbox test's CBT hook sends, works headless too; under the fake there is no dialog
/// and a DefWindowProc stand-in has none): None for every other window and message.
// Wine: dlls/user32/button.c ButtonWndProc_common WM_LBUTTONDOWN and WM_KEYDOWN VK_SPACE
// (capture, pressed, focus), WM_LBUTTONUP and WM_KEYUP VK_SPACE (released inside the client
// area, or the key: BN_CLICKED to the parent), WM_CAPTURECHANGED.
pub(crate) fn button_proc(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32) -> Option<u32> {
    let key = matches!(msg, WM_KEYDOWN | WM_KEYUP);
    if !(matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CAPTURECHANGED) || key && w == VK_SPACE)
        || !super::dialog_modal::real_loop()
    {
        return None;
    }
    let (style, parent, id) =
        super::wnd::with_window(HWND::from_raw(hwnd), |w| (w.style, w.parent, w.id))?;
    if !matches!(style & BS_TYPEMASK, BS_PUSHBUTTON | BS_DEFPUSHBUTTON)
        || !super::dialog::has_info(parent)
        || !super::wnd::class_name_of(hwnd).is_some_and(|c| c.eq_ignore_ascii_case("button"))
    {
        return None;
    }
    let pressed = |set: Option<bool>| {
        let mut p = PRESSED.lock().unwrap_or_else(|e| e.into_inner());
        let was = p.contains(&hwnd);
        match set {
            Some(true) => p.insert(hwnd),
            Some(false) => p.remove(&hwnd),
            None => false,
        };
        was
    };
    match msg {
        WM_LBUTTONDOWN => {
            super::SetCapture(ctx, HWND::from_raw(hwnd));
            pressed(Some(true));
            super::SetFocus(ctx, HWND::from_raw(hwnd));
            dirty();
        }
        WM_KEYDOWN => {
            pressed(Some(true));
            super::SetCapture(ctx, HWND::from_raw(hwnd));
            dirty();
        }
        WM_LBUTTONUP | WM_KEYUP => {
            if !pressed(Some(false)) {
                return Some(0);
            }
            dirty();
            let (x, y) = (
                (l & 0xffff) as u16 as i16 as i32,
                (l >> 16) as u16 as i16 as i32,
            );
            let r = super::wnd::get_rect(HWND::from_raw(hwnd))?;
            let inside = key
                || x >= 0
                    && y >= 0
                    && x < r.right.saturating_sub(r.left)
                    && y < r.bottom.saturating_sub(r.top);
            super::ReleaseCapture(ctx);
            if inside {
                super::wnd::send_message(
                    ctx,
                    parent,
                    WM_COMMAND,
                    id & 0xffff | BN_CLICKED << 16,
                    hwnd,
                );
            }
        }
        _ => {
            // WM_CAPTURECHANGED: another window took the mouse; the button pops up.
            if l != hwnd && pressed(Some(false)) {
                dirty();
            }
        }
    }
    Some(0)
}

/// Whether a push button is drawn held down.
fn is_pressed(hwnd: u32) -> bool {
    PRESSED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&hwnd)
}

/// Scratch guest memory for drawing calls: RECTs and UTF-16 text.
struct Scratch {
    rect: u32,
    text: u32,
}

const TEXT_MAX: usize = 1024;

/// Show the canvas: the host window's pixels with `dlgs` drawn over them, bottom first (none:
/// the pixels, or the desktop's colour where the program has drawn none).
///
/// H88: hold `user32::lock()` while reading `window.pixels` and copying them into the overlay so
/// a concurrent `Window::fit` cannot free or reallocate the buffer underneath.
fn present(ctx: &mut Context, dlgs: &[u32]) {
    // (A RECT, then TEXT_MAX UTF-16 units.)
    const SCRATCH_LEN: u32 = 2064;
    let Some((w, h, len, overlay, copied)) = ({
        let st = super::lock();
        let Some((w, h, pixels)) = st.window.as_ref().map(|h| (h.width, h.height, h.pixels)) else {
            return;
        };
        let Some(len) = w.checked_mul(h).and_then(|n| n.checked_mul(4)) else {
            return;
        };
        if len == 0 {
            return;
        }
        let Some(total) = len.checked_add(SCRATCH_LEN) else {
            return;
        };
        let Some(overlay) = crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, total)
            .filter(|&a| a != 0)
        else {
            log::warn!("dialog in the canvas: no memory for a {w}x{h} overlay; not drawn");
            return;
        };
        let (o, l) = (overlay as usize, len as usize);
        let copied = pixels.is_some_and(|p| {
            let p = p as usize;
            p.checked_add(l)
                .is_some_and(|end| end <= ctx.memory.bytes.len())
                && o.checked_add(l)
                    .is_some_and(|end| end <= ctx.memory.bytes.len())
                && {
                    ctx.memory.bytes.copy_within(p..p.wrapping_add(l), o);
                    true
                }
        });
        Some((w, h, len, overlay, copied))
    }) else {
        return;
    };
    let sc = Scratch {
        rect: overlay.wrapping_add(len),
        text: overlay.wrapping_add(len).wrapping_add(16),
    };
    let (o, l) = (overlay as usize, len as usize);
    // (new_memory_dc: release_dc frees the bitmap object with the DC.)
    let bitmap = crate::gdi32::Bitmap::new_simple(w, h, overlay);
    let hdc = crate::gdi32::lock().new_memory_dc(bitmap);
    if !copied {
        fill(
            ctx,
            hdc,
            &sc,
            RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            },
            COLOR_BACKGROUND,
        );
    }
    for &dlg in dlgs {
        draw_dialog(ctx, hdc, &sc, dlg);
    }
    // What they say, for the log if nobody can see them (vulkan.rs note_2d).
    let said = match super::uses_vulkan() {
        true => spoken(dlgs),
        false => String::new(),
    };
    crate::gdi32::lock().release_dc(hdc);
    {
        if let Some(bytes) = ctx.memory.bytes.get(o..o.wrapping_add(l)) {
            #[cfg(test)]
            {
                *LAST_FRAME.lock().unwrap_or_else(|e| e.into_inner()) = (w, h, bytes.to_vec());
                if !dlgs.is_empty() {
                    *SHOWN_FRAME.lock().unwrap_or_else(|e| e.into_inner()) = (w, h, bytes.to_vec());
                }
            }
            super::window::dump_frame(w, h, || Some(bytes.into()));
            let mut st = super::lock();
            if let Some(win) = st.window.as_mut() {
                if win.surface.is_none() {
                    let s = win.host.create_surface(w, h);
                    win.surface = Some(s);
                }
                if let Some(surface) = win.surface.as_mut() {
                    surface.set_pixels(bytes, w.wrapping_mul(4));
                    win.host.render(surface);
                }
                super::vulkan::note_2d(win, Some(&said));
            }
        }
    }
    crate::idle::progress(crate::idle::Progress::Frame);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, overlay);
}

fn put_rect(ctx: &mut Context, sc: &Scratch, r: RECT) -> Ptr<RECT> {
    let _ = Ptr::<RECT>::new(sc.rect).write(&mut ctx.memory, r);
    Ptr::new(sc.rect)
}

fn fill(ctx: &mut Context, hdc: crate::gdi32::HDC, sc: &Scratch, r: RECT, color: i32) {
    if r.right <= r.left || r.bottom <= r.top {
        return;
    }
    let brush = super::GetSysColorBrush(ctx, color);
    let p = put_rect(ctx, sc, r);
    super::FillRect(ctx, hdc, p, brush);
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

/// A 1-pixel edge: `tl` along the top and left, `br` along the bottom and right (Windows 9x's
/// DrawEdge half-edges).
fn edge(ctx: &mut Context, hdc: crate::gdi32::HDC, sc: &Scratch, r: &RECT, tl: i32, br: i32) {
    let (l, t, rr, b) = (r.left, r.top, r.right, r.bottom);
    fill(
        ctx,
        hdc,
        sc,
        rect(l, t, rr.saturating_sub(1), t.saturating_add(1)),
        tl,
    );
    fill(
        ctx,
        hdc,
        sc,
        rect(l, t, l.saturating_add(1), b.saturating_sub(1)),
        tl,
    );
    fill(ctx, hdc, sc, rect(l, b.saturating_sub(1), rr, b), br);
    fill(ctx, hdc, sc, rect(rr.saturating_sub(1), t, rr, b), br);
}

fn inset(r: &RECT, n: i32) -> RECT {
    rect(
        r.left.saturating_add(n),
        r.top.saturating_add(n),
        r.right.saturating_sub(n),
        r.bottom.saturating_sub(n),
    )
}

/// Draw `text` in `r` with DrawTextW's `format`, in system colour `color`.
fn text(
    ctx: &mut Context,
    hdc: crate::gdi32::HDC,
    sc: &Scratch,
    r: RECT,
    s: &[u16],
    color: i32,
    format: u32,
) {
    let n = s.len().min(TEXT_MAX);
    let bytes: Vec<u8> = s.iter().take(n).flat_map(|c| c.to_le_bytes()).collect();
    crate::guest::write_bytes(&mut ctx.memory, sc.text, &bytes);
    let c = super::GetSysColor(ctx, color);
    crate::gdi32::SetTextColor(ctx, hdc, c);
    crate::gdi32::SetBkMode(ctx, hdc, TRANSPARENT);
    put_rect(ctx, sc, r);
    super::DrawTextW(ctx, hdc, sc.text, n as i32, sc.rect, format);
}

/// The texts of the dialogs and their controls.
fn spoken(dlgs: &[u32]) -> String {
    let all = dlgs
        .iter()
        .flat_map(|&d| std::iter::once(d).chain(controls(d)));
    let texts = all.map(|w| String::from_utf16_lossy(&window_text(w)));
    let texts: Vec<String> = texts.filter(|t| !t.trim().is_empty()).collect();
    texts.join(" / ")
}

fn window_text(hwnd: u32) -> Vec<u16> {
    super::lock()
        .windows
        .texts
        .get(&hwnd)
        .cloned()
        .unwrap_or_default()
}

/// The dialog in the Windows 9x look: DS_MODALFRAME's raised 3D frame, the active caption bar
/// with its text and close box, the face-coloured client area, and its controls.
fn draw_dialog(ctx: &mut Context, hdc: crate::gdi32::HDC, sc: &Scratch, dlg: u32) {
    let Some(at) = origin(dlg) else { return };
    let font =
        crate::gdi32::GetStockObject(ctx, Ok(crate::gdi32::GetStockObjectArg::DEFAULT_GUI_FONT));
    crate::gdi32::SelectObject(ctx, hdc, font);
    fill(ctx, hdc, sc, at, COLOR_3DFACE);
    edge(ctx, hdc, sc, &at, COLOR_3DLIGHT, COLOR_3DDKSHADOW);
    edge(
        ctx,
        hdc,
        sc,
        &inset(&at, 1),
        COLOR_3DHILIGHT,
        COLOR_3DSHADOW,
    );
    if style_of(dlg) & WS_CAPTION == WS_CAPTION {
        let bar = caption_bar(&at);
        fill(ctx, hdc, sc, bar, COLOR_ACTIVECAPTION);
        // The close box: a raised button at the bar's right end, an X on it.
        let close = close_box(&at);
        let (bx, by) = (close.left, close.top);
        fill(ctx, hdc, sc, close, COLOR_3DFACE);
        edge(ctx, hdc, sc, &close, COLOR_3DHILIGHT, COLOR_3DDKSHADOW);
        edge(
            ctx,
            hdc,
            sc,
            &inset(&close, 1),
            COLOR_3DLIGHT,
            COLOR_3DSHADOW,
        );
        for (i, j) in (4..10).zip((4..10).rev()) {
            // (Two diagonals: i runs right, j left, one row each.)
            let (x0, y0) = (bx.saturating_add(i), by.saturating_add(i).saturating_sub(1));
            let x1 = bx.saturating_add(j);
            fill(
                ctx,
                hdc,
                sc,
                rect(x0, y0, x0.saturating_add(2), y0.saturating_add(1)),
                COLOR_BTNTEXT,
            );
            fill(
                ctx,
                hdc,
                sc,
                rect(x1, y0, x1.saturating_add(2), y0.saturating_add(1)),
                COLOR_BTNTEXT,
            );
        }
        let caption = window_text(dlg);
        let tr = rect(
            bar.left.saturating_add(3),
            bar.top,
            bx.saturating_sub(2),
            bar.bottom,
        );
        let fmt = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
        // (Bold, as the 9x caption font: the text twice, a pixel apart.)
        text(ctx, hdc, sc, tr, &caption, COLOR_CAPTIONTEXT, fmt);
        let tr = rect(
            tr.left.saturating_add(1),
            tr.top,
            tr.right.saturating_add(1),
            tr.bottom,
        );
        text(ctx, hdc, sc, tr, &caption, COLOR_CAPTIONTEXT, fmt);
    }
    let focus = super::GetFocus(ctx).to_raw();
    let mut list = controls(dlg);
    list.reverse(); // (bottom first, so the top one is drawn last)
    // (Group boxes first: they are frames around other controls, and paint no interior.)
    list.sort_by_key(|&c| !transparent(c));
    for c in list {
        let Some(r) = child_on_canvas(dlg, &at, c) else {
            continue;
        };
        draw_control(ctx, hdc, sc, c, r, focus == c);
    }
}

fn draw_control(
    ctx: &mut Context,
    hdc: crate::gdi32::HDC,
    sc: &Scratch,
    c: u32,
    r: RECT,
    focused: bool,
) {
    let class = super::wnd::class_name_of(c)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let style = style_of(c);
    let s = window_text(c);
    match class.as_str() {
        "button" if matches!(style & BS_TYPEMASK, BS_PUSHBUTTON | BS_DEFPUSHBUTTON) => {
            let default = style & BS_TYPEMASK == BS_DEFPUSHBUTTON;
            let pressed = is_pressed(c);
            fill(ctx, hdc, sc, r, COLOR_3DFACE);
            let mut face = r;
            if default || focused {
                edge(ctx, hdc, sc, &face, COLOR_WINDOWFRAME, COLOR_WINDOWFRAME);
                face = inset(&face, 1);
            }
            if pressed {
                edge(ctx, hdc, sc, &face, COLOR_3DSHADOW, COLOR_3DSHADOW);
            } else {
                edge(ctx, hdc, sc, &face, COLOR_3DHILIGHT, COLOR_3DDKSHADOW);
                edge(
                    ctx,
                    hdc,
                    sc,
                    &inset(&face, 1),
                    COLOR_3DLIGHT,
                    COLOR_3DSHADOW,
                );
            }
            let shift = pressed as i32;
            let tr = rect(
                r.left.saturating_add(shift),
                r.top.saturating_add(shift),
                r.right.saturating_add(shift),
                r.bottom.saturating_add(shift),
            );
            text(
                ctx,
                hdc,
                sc,
                tr,
                &s,
                COLOR_BTNTEXT,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        "button" if style & BS_TYPEMASK == BS_GROUPBOX => {
            // An etched frame through the middle of the text's first line, the text on a gap at
            // its top left; the inside left as it is (Wine: button.c GB_Paint).
            let mut tr = rect(
                r.left.saturating_add(8),
                r.top,
                r.right.saturating_sub(8),
                r.bottom,
            );
            let n = s.len().min(TEXT_MAX);
            let bytes: Vec<u8> = s.iter().take(n).flat_map(|c| c.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, sc.text, &bytes);
            put_rect(ctx, sc, tr);
            let fmt = DT_SINGLELINE | DT_NOPREFIX;
            super::DrawTextW(ctx, hdc, sc.text, n as i32, sc.rect, fmt | DT_CALCRECT);
            if let Some(m) = Ptr::<RECT>::new(sc.rect).read(&ctx.memory) {
                tr = m;
            }
            let mid = r.top.saturating_add(tr.bottom.saturating_sub(tr.top) >> 1);
            let fr = rect(r.left, mid, r.right, r.bottom);
            edge(ctx, hdc, sc, &fr, COLOR_3DSHADOW, COLOR_3DHILIGHT);
            edge(
                ctx,
                hdc,
                sc,
                &inset(&fr, 1),
                COLOR_3DHILIGHT,
                COLOR_3DSHADOW,
            );
            if n > 0 {
                let gap = rect(
                    tr.left.saturating_sub(2),
                    tr.top,
                    tr.right.saturating_add(2),
                    tr.bottom,
                );
                fill(ctx, hdc, sc, gap, COLOR_3DFACE);
                text(ctx, hdc, sc, tr, &s, COLOR_BTNTEXT, fmt);
            }
        }
        "static" if style & SS_TYPEMASK <= SS_RIGHT => {
            let align = match style & SS_TYPEMASK {
                SS_CENTER => DT_CENTER,
                SS_RIGHT => DT_RIGHT,
                _ => 0,
            };
            let prefix = if style & SS_NOPREFIX != 0 {
                DT_NOPREFIX
            } else {
                0
            };
            text(
                ctx,
                hdc,
                sc,
                r,
                &s,
                COLOR_BTNTEXT,
                align | DT_WORDBREAK | prefix,
            );
        }
        "button" if matches!(style & BS_TYPEMASK, 0x2 | 0x3 | 0x4 | 0x5 | 0x6 | 0x9) => {
            // Check box / radio button in a canvas dialog: read state from stdctrl and draw it.
            let checked = super::stdctrl::button_check_state(c);
            fill(ctx, hdc, sc, r, COLOR_3DFACE);
            let box_sz = 13i32;
            let by = r
                .top
                .saturating_add(r.bottom.saturating_sub(r.top).saturating_sub(box_sz).max(0) >> 1);
            let rbox = rect(
                r.left,
                by,
                r.left.saturating_add(box_sz),
                by.saturating_add(box_sz),
            );
            fill(ctx, hdc, sc, rbox, COLOR_3DHILIGHT);
            edge(ctx, hdc, sc, &rbox, COLOR_3DSHADOW, COLOR_3DHILIGHT);
            if checked != 0 {
                let mark_col = if checked == 2 {
                    COLOR_3DSHADOW
                } else {
                    COLOR_BTNTEXT
                };
                fill(ctx, hdc, sc, inset(&rbox, 3), mark_col);
            }
            let rtext = rect(
                r.left.saturating_add(box_sz).saturating_add(4),
                r.top,
                r.right,
                r.bottom,
            );
            text(
                ctx,
                hdc,
                sc,
                rtext,
                &s,
                COLOR_BTNTEXT,
                DT_SINGLELINE | DT_VCENTER,
            );
        }
        _ => {
            crate::faked::faked!(
                "user32",
                "dialog_canvas: unhandled control class drawn as a face-coloured placeholder box"
            );
            fill(ctx, hdc, sc, r, COLOR_3DFACE);
            edge(ctx, hdc, sc, &r, COLOR_3DSHADOW, COLOR_3DHILIGHT);
        }
    }
}

#[cfg(test)]
pub(super) fn draw_control_for_test(
    ctx: &mut Context,
    hdc: crate::gdi32::HDC,
    c: u32,
    w: i32,
    h: i32,
) {
    let scratch_base = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, 2064);
    let sc = Scratch {
        rect: scratch_base,
        text: scratch_base.wrapping_add(16),
    };
    draw_control(ctx, hdc, &sc, c, rect(0, 0, w, h), false);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, scratch_base);
}
