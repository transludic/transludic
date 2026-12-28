// provenance: clean (the recorded rows of ticket 3625, probe doom30.c, and
// learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-updatelayeredwindow)
//! UpdateLayeredWindow. Our windows have no transparency: the position, size and contents reach
//! the window; a colour key or an alpha can't be shown and is logged.

#![allow(non_snake_case)]

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Context;

use crate::gdi32::{self, HDC};
use crate::user32::HWND;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

const GWL_EXSTYLE: i32 = -20;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const ULW_COLORKEY: u32 = 1;
const ULW_ALPHA: u32 = 2;
const ULW_OPAQUE: u32 = 4;
const AC_SRC_ALPHA: u8 = 1;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOZORDER: u32 = 0x4;
const SWP_NOACTIVATE: u32 = 0x10;
const SRCCOPY: u32 = 0x00cc_0020;

/// The windows SetLayeredWindowAttributes was called for: UpdateLayeredWindow refuses them
/// until WS_EX_LAYERED has been cleared (SetWindowLong tells us).
static HAVE_ATTRIBUTES: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

fn attributes() -> MutexGuard<'static, BTreeSet<u32>> {
    HAVE_ATTRIBUTES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// SetLayeredWindowAttributes was called for `hwnd`: it counts for a layered window only.
pub(super) fn note_layered_attributes(ctx: &mut Context, hwnd: HWND) {
    if super::IsWindow(ctx, hwnd)
        && super::GetWindowLongA(ctx, hwnd, GWL_EXSTYLE) & WS_EX_LAYERED != 0
    {
        attributes().insert(hwnd.to_raw());
    }
}

/// `hwnd`'s WS_EX_LAYERED was cleared. Called under the user32 lock: takes only ours.
pub(super) fn forget_layered_attributes(hwnd: u32) {
    attributes().remove(&hwnd);
}

fn fail(error: u32) -> bool {
    crate::kernel32::set_last_error(error);
    false
}

/// Two 32-bit numbers at `at` (a POINT or SIZE, the same for every program).
fn pair(ctx: &Context, at: u32) -> Option<(i32, i32)> {
    let b = crate::guest::user_bytes(&ctx.memory, at, 8)?;
    let [a, b, c, d, e, f, g, h]: [u8; 8] = b.try_into().ok()?;
    Some((
        i32::from_le_bytes([a, b, c, d]),
        i32::from_le_bytes([e, f, g, h]),
    ))
}

/// Moves and sizes a WS_EX_LAYERED window, sending it no messages, and replaces its contents
/// from `hdcSrc`. hdcDst only matters for palettes and is not used. The documentation says
/// hdcDst and psize must be NULL without hdcSrc, but names no failure, and the recording moves
/// and sizes such a window. A psize that reaches past the source bitmap fails, with the window
/// already moved and sized.
///
/// https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-updatelayeredwindow
/// Wine: the recorded rows "UpdateLayeredWindow ...".
#[win32_derive::dllexport(nolock)]
pub fn UpdateLayeredWindow(
    ctx: &mut Context,
    hWnd: HWND,
    _hdcDst: HDC,
    pptDst: u32,
    psize: u32,
    hdcSrc: HDC,
    pptSrc: u32,
    _crKey: u32,
    pblend: u32,
    dwFlags: u32,
) -> bool {
    if !super::IsWindow(ctx, hWnd) || dwFlags & !(ULW_COLORKEY | ULW_ALPHA | ULW_OPAQUE) != 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if super::GetWindowLongA(ctx, hWnd, GWL_EXSTYLE) & WS_EX_LAYERED == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if attributes().contains(&hWnd.to_raw()) {
        return fail(ERROR_INVALID_PARAMETER);
    }

    // Everything the program points at is read before anything changes.
    let position = match pptDst {
        0 => None,
        at => match pair(ctx, at) {
            Some(p) => Some(p),
            None => return fail(ERROR_INVALID_PARAMETER),
        },
    };
    let size = match psize {
        0 => None,
        at => match pair(ctx, at) {
            Some((w, h)) if w > 0 && h > 0 => Some((w, h)),
            _ => return fail(ERROR_INVALID_PARAMETER),
        },
    };
    let source = match pptSrc {
        0 => (0, 0),
        at => match pair(ctx, at) {
            Some(p) => p,
            None => return fail(ERROR_INVALID_PARAMETER),
        },
    };
    let source_size = if hdcSrc.is_null() {
        None
    } else {
        let bitmap = gdi32::lock()
            .dcs
            .get(hdcSrc)
            .map(|dc| (dc.bitmap.1.width, dc.bitmap.1.height));
        match bitmap {
            Some((w, h)) => Some((
                i32::try_from(w).unwrap_or(i32::MAX),
                i32::try_from(h).unwrap_or(i32::MAX),
            )),
            None => return fail(ERROR_INVALID_HANDLE),
        }
    };
    if pblend != 0 {
        // BLENDFUNCTION: BlendOp, BlendFlags, SourceConstantAlpha, AlphaFormat.
        let Some(&[_, _, alpha, format]) =
            crate::guest::user_bytes(&ctx.memory, pblend, 4).and_then(|b| b.first_chunk::<4>())
        else {
            return fail(ERROR_INVALID_PARAMETER);
        };
        if dwFlags & ULW_ALPHA != 0 && (alpha != 255 || format & AC_SRC_ALPHA != 0) {
            crate::faked::faked!(kind: "differs", "user32", "UpdateLayeredWindow: the window is shown opaque (no alpha)");
        }
    }
    if dwFlags & ULW_COLORKEY != 0 {
        crate::faked::faked!(kind: "differs", "user32", "UpdateLayeredWindow: the colour key's pixels are shown (no transparency)");
    }

    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
    if position.is_none() {
        flags |= SWP_NOMOVE;
    }
    if size.is_none() {
        flags |= SWP_NOSIZE;
    }
    if position.is_some() || size.is_some() {
        let (x, y) = position.unwrap_or((0, 0));
        let (w, h) = size.unwrap_or((0, 0));
        // (Not SetWindowPos itself, which also activates.)
        super::window::set_window_pos(ctx, hWnd, 0, x, y, w, h, flags);
    }
    if let Some((bw, bh)) = source_size {
        if let Some((w, h)) = size {
            let past = |from: i32, len: i32, of: i32| {
                from < 0 || i64::from(from) + i64::from(len) > i64::from(of)
            };
            if past(source.0, w, bw) || past(source.1, h, bh) {
                return fail(ERROR_INVALID_PARAMETER);
            }
        }
        // Without psize the window keeps its size.
        let (w, h) = size.unwrap_or_else(|| {
            let rest = (bw.saturating_sub(source.0), bh.saturating_sub(source.1));
            super::wnd::with_window(hWnd, |w| {
                (
                    rest.0.min(w.rect.right.saturating_sub(w.rect.left)),
                    rest.1.min(w.rect.bottom.saturating_sub(w.rect.top)),
                )
            })
            .unwrap_or(rest)
        });
        let dc = super::GetDC(ctx, hWnd);
        if dc.is_null() {
            crate::faked::faked!(kind: "differs", "user32", "UpdateLayeredWindow: the window has no DC, its contents are not shown");
        } else {
            gdi32::BitBlt(ctx, dc, 0, 0, w, h, hdcSrc, source.0, source.1, SRCCOPY);
            super::ReleaseDC(ctx, hWnd, dc);
        }
    }
    true
}
