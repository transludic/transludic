//! Where a minimized window is, and where it comes back to (issue 3517). A top-level window goes
//! to -32000,-32000 and a child to the bottom of its parent, side by side, both 160x31; the rect
//! it had is kept for the restore and for GetWindowPlacement. Recorded: the "top" and "child"
//! rows of testdata/user32_64_windows.wine.txt.

use runtime::Context;

use crate::RECT;

use super::HWND;

const WIDTH: i32 = 160;
const HEIGHT: i32 = 31;
const TOP_LEVEL_AT: (i32, i32) = (-32000, -32000);
const WS_CHILD: u32 = 0x4000_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
const SW_MINIMIZE: u32 = 6;
const SW_RESTORE: u32 = 9;

/// Kept from a window's first minimize until it is destroyed.
#[derive(Clone, Copy)]
pub(crate) struct Iconic {
    /// The window rect to restore to, as WndInfo keeps it (a child's in its parent).
    pub normal: RECT,
    /// Where it goes when minimized.
    pub min_pos: (i32, i32),
}

/// The first place along the bottom of `parent` that no other minimized child of it has, then
/// the rows above.
fn child_slot(ws: &super::Windows, hwnd: u32, parent: u32) -> (i32, i32) {
    let (width, height) = super::wnd::client_size_in(ws, parent).unwrap_or((WIDTH, HEIGHT));
    let columns = width.checked_div(WIDTH).unwrap_or(0).max(1);
    let place = |i: i32| {
        let column = i.checked_rem(columns).unwrap_or(0);
        let row = i.checked_div(columns).unwrap_or(0);
        (
            column.saturating_mul(WIDTH),
            height.saturating_sub(row.saturating_add(1).saturating_mul(HEIGHT)),
        )
    };
    let taken: Vec<(i32, i32)> = ws
        .windows
        .iter()
        .filter(|&(&h, w)| {
            h != hwnd
                && w.parent == parent
                && w.style & (WS_CHILD | WS_MINIMIZE) == WS_CHILD | WS_MINIMIZE
        })
        .map(|(_, w)| (w.rect.left, w.rect.top))
        .collect();
    (0..4096)
        .map(place)
        .find(|at| !taken.contains(at))
        .unwrap_or_else(|| place(0))
}

/// Keeps the window's rect as the one to restore to, and gives the x, y, width and height it
/// takes minimized; None for a window user32 has no record of.
pub(crate) fn minimized_rect(hwnd: u32) -> Option<[i32; 4]> {
    let mut st = super::lock();
    let ws = &mut st.windows;
    let w = ws.windows.get(&hwnd)?;
    let (normal, style, parent) = (w.rect, w.style, w.parent);
    let min_pos = match ws.iconic.get(&hwnd) {
        Some(kept) => kept.min_pos,
        None if style & WS_CHILD != 0 => child_slot(ws, hwnd, parent),
        None => TOP_LEVEL_AT,
    };
    ws.iconic.insert(hwnd, Iconic { normal, min_pos });
    Some([min_pos.0, min_pos.1, WIDTH, HEIGHT])
}

/// The x, y, width and height to restore to.
pub(crate) fn normal_rect(hwnd: u32) -> Option<[i32; 4]> {
    let r = super::lock().windows.iconic.get(&hwnd)?.normal;
    Some([
        r.left,
        r.top,
        r.right.wrapping_sub(r.left),
        r.bottom.wrapping_sub(r.top),
    ])
}

/// SetWindowPlacement's rect to restore to, and for a child the place to take when minimized
/// (a top-level window's stays off the screen).
pub(crate) fn set_placement(hwnd: u32, normal: RECT, min_pos: Option<(i32, i32)>) {
    let mut st = super::lock();
    let ws = &mut st.windows;
    let Some(w) = ws.windows.get(&hwnd) else {
        return;
    };
    let (style, parent) = (w.style, w.parent);
    let min_pos = match (min_pos, ws.iconic.get(&hwnd)) {
        (Some(at), _) if style & WS_CHILD != 0 => at,
        (_, Some(kept)) => kept.min_pos,
        _ if style & WS_CHILD != 0 => child_slot(ws, hwnd, parent),
        _ => TOP_LEVEL_AT,
    };
    ws.iconic.insert(hwnd, Iconic { normal, min_pos });
}

/// CloseWindow's work: a top-level window minimized (and shown, if hidden); false, with nothing
/// done and the last error left alone, for a child, and false for no window (recorded:
/// testdata/user32_closewindow.wine.txt; for no
/// window Wine says TRUE and sets ERROR_INVALID_WINDOW_HANDLE, we keep FALSE).
pub(crate) fn minimize_window(ctx: &mut Context, hwnd: HWND) -> bool {
    let raw = hwnd.to_raw();
    if !super::wnd::is_window(raw) {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    }
    if super::wnd::with_window(hwnd, |w| w.style & WS_CHILD != 0) == Some(true) {
        return false;
    }
    super::ShowWindow(ctx, hwnd, SW_MINIMIZE);
    true
}

/// OpenIcon's work: a minimized window restored; false for one that isn't minimized (the last
/// error left alone) and for no window (recorded: testdata/user32_closewindow.wine.txt).
pub(crate) fn restore_window(ctx: &mut Context, hwnd: HWND) -> bool {
    if !super::wnd::is_window(hwnd.to_raw()) {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    }
    if !super::IsIconic(ctx, hwnd) {
        return false;
    }
    super::ShowWindow(ctx, hwnd, SW_RESTORE);
    true
}
