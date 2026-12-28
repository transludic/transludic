// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// redraw follows Wine's dlls/win32u/dce.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/dce.c:
//   Copyright 1993, 1994, 1995, 2001, 2004, 2005, 2008 Alexandre Julliard
//   Copyright 1996, 1997, 1999 Alex Korobka
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Update regions and WM_PAINT for every window, as Wine keeps them: the server's per-window
//! update region and paint flags (server/window.c redraw_window, get_update_region,
//! find_window_to_repaint) and win32u's painting calls on them (dlls/win32u/dce.c
//! NtUserRedrawWindow, NtUserBeginPaint, NtUserEndPaint, NtUserGetUpdateRect,
//! NtUserInvalidateRect, NtUserValidateRect, update_now, erase_now).
//!
//! Where we do less than Wine (faked): a window's update region is kept as its bounding box
//! (validating part of it shrinks the box only when the validated rect spans it; GetUpdateRect
//! reports the box in Wine too), there are no regions (a RedrawWindow region counts as the
//! whole window), windows have no non-client area (no WM_NCPAINT), and only the host window has
//! pixels to erase.

use std::collections::BTreeMap;

use runtime::Context;

use super::HWND;
use crate::RECT;

pub const RDW_INVALIDATE: u32 = 0x0001;
pub const RDW_INTERNALPAINT: u32 = 0x0002;
pub const RDW_ERASE: u32 = 0x0004;
pub const RDW_VALIDATE: u32 = 0x0008;
pub const RDW_NOINTERNALPAINT: u32 = 0x0010;
pub const RDW_NOERASE: u32 = 0x0020;
pub const RDW_NOCHILDREN: u32 = 0x0040;
pub const RDW_ALLCHILDREN: u32 = 0x0080;
pub const RDW_UPDATENOW: u32 = 0x0100;
pub const RDW_ERASENOW: u32 = 0x0200;
pub const RDW_FRAME: u32 = 0x0400;
pub const RDW_NOFRAME: u32 = 0x0800;

const WS_CHILD: u32 = 0x4000_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
const WS_CLIPCHILDREN: u32 = 0x0200_0000;
const WM_PAINT: u32 = 0x000f;
const WM_ERASEBKGND: u32 = 0x0014;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

/// A window's paint state (server/window.c: update_region and paint_flags).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Update {
    /// The update region's bounding box, in client coordinates; empty: no update region.
    pub rect: RECT,
    /// PAINT_ERASE: WM_ERASEBKGND is still to be sent.
    pub erase: bool,
    /// PAINT_DELAYED_ERASE: WM_ERASEBKGND was sent and not handled; BeginPaint's fErase.
    pub delayed_erase: bool,
    /// PAINT_INTERNAL: a WM_PAINT is due without an update region (RDW_INTERNALPAINT).
    pub internal: bool,
}

impl Update {
    fn needs_repaint(&self) -> bool {
        !is_empty(&self.rect) || self.internal
    }
}

/// Each window's paint state; a window without one has nothing to paint.
pub type Updates = BTreeMap<u32, Update>;

fn is_empty(r: &RECT) -> bool {
    r.left >= r.right || r.top >= r.bottom
}

fn intersect(a: &RECT, b: &RECT) -> RECT {
    let r = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    if is_empty(&r) { RECT::default() } else { r }
}

fn union(a: &RECT, b: &RECT) -> RECT {
    if is_empty(a) {
        return *b;
    }
    if is_empty(b) {
        return *a;
    }
    RECT {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn offset(r: &RECT, dx: i32, dy: i32) -> RECT {
    RECT {
        left: r.left.wrapping_add(dx),
        top: r.top.wrapping_add(dy),
        right: r.right.wrapping_add(dx),
        bottom: r.bottom.wrapping_add(dy),
    }
}

/// `region` less `cut`, as a bounding box: exact when `cut` covers it, or spans it and takes a
/// band off one side; otherwise the box stays (faked: a region with a hole isn't kept).
fn subtract(region: &RECT, cut: &RECT) -> RECT {
    let i = intersect(region, cut);
    if is_empty(&i) {
        return *region;
    }
    if i == *region {
        return RECT::default();
    }
    let mut r = *region;
    if i.left == r.left && i.right == r.right {
        if i.top == r.top {
            r.top = i.bottom;
            return r;
        }
        if i.bottom == r.bottom {
            r.bottom = i.top;
            return r;
        }
    }
    if i.top == r.top && i.bottom == r.bottom {
        if i.left == r.left {
            r.left = i.right;
            return r;
        }
        if i.right == r.right {
            r.right = i.left;
            return r;
        }
    }
    crate::faked::faked!(
        "user32",
        "ValidateRect/RedrawWindow: an update region with a hole is kept as its bounding box"
    );
    r
}

fn host_hwnd_in(st: &super::State) -> Option<u32> {
    Some(st.window.as_ref()?.hwnd.to_raw())
}

fn is_legacy_host_in(st: &super::State, hwnd: u32) -> bool {
    hwnd == super::wnd::LEGACY_HOST_HWND
        && host_hwnd_in(st) == Some(hwnd)
        && !st.windows.windows.contains_key(&hwnd)
}

/// A window of the program that keeps no record in the window table: the legacy host window.
fn is_legacy_host(hwnd: u32) -> bool {
    // (Handle 1 only: a destroyed table window the host still names isn't one; issue 1023.)
    is_legacy_host_in(&super::lock(), hwnd)
}

/// The client area's size: a table window's client rect (its window rect less its frame,
/// wnd::recalc_client), or the host window's. Update regions are in client coordinates and
/// clipped to it (Wine: server/window.c redraw_window crops to the client for the client's
/// update region; the frame is non-client).
pub(crate) fn client_size(hwnd: u32) -> Option<(i32, i32)> {
    let st = super::lock();
    if st.windows.windows.contains_key(&hwnd) {
        return super::wnd::client_size_in(&st.windows, hwnd);
    }
    if is_legacy_host_in(&st, hwnd) {
        let w = st.window.as_ref()?;
        return Some((w.width as i32, w.height as i32));
    }
    None
}

fn client_rect(hwnd: u32) -> Option<RECT> {
    let (w, h) = client_size(hwnd)?;
    Some(RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    })
}

fn is_visible_in(st: &super::State, hwnd: u32) -> bool {
    if is_legacy_host_in(st, hwnd) {
        return true;
    }
    let ws = &st.windows;
    let mut h = hwnd;
    for _ in 0..64 {
        // A child of the legacy host (shown) or of the desktop: visible as far as its parents
        // go (issue 1026: the walk failed there, so such a child was never painted).
        if h != hwnd && (h == super::DESKTOP_HWND || is_legacy_host_in(st, h)) {
            return true;
        }
        let Some(w) = ws.windows.get(&h) else {
            return false;
        };
        if !w.visible {
            return false;
        }
        if w.style & WS_CHILD == 0 {
            return true;
        }
        h = w.parent;
    }
    false
}

/// Whether the window, or a parent of it, is minimized. Such a window keeps no update region
/// (InvalidateRect leaves GetUpdateRect FALSE); a minimized window that is visible still gets
/// the one WM_PAINT of RDW_INTERNALPAINT, its children none. Recorded: the "paint." rows of
/// testdata/user32_64_windows.wine.txt.
fn is_minimized_in(ws: &super::Windows, hwnd: u32) -> bool {
    let mut h = hwnd;
    for _ in 0..64 {
        let Some(w) = ws.windows.get(&h) else {
            return false;
        };
        if w.style & WS_MINIMIZE != 0 {
            return true;
        }
        if w.style & WS_CHILD == 0 {
            return false;
        }
        h = w.parent;
    }
    false
}

fn is_minimized(hwnd: u32) -> bool {
    is_minimized_in(&super::lock().windows, hwnd)
}

/// Whether a WM_PAINT is due for a window that is visible.
fn paint_due_in(st: &super::State, hwnd: u32) -> bool {
    st.windows.updates.get(&hwnd).is_some_and(|u| {
        if is_minimized_in(&st.windows, hwnd) {
            u.internal
        } else {
            u.needs_repaint()
        }
    })
}

/// server/window.c is_visible: the window and each ancestor are WS_VISIBLE (the legacy host
/// window is always shown).
fn is_visible(hwnd: u32) -> bool {
    is_visible_in(&super::lock(), hwnd)
}

fn style_of(hwnd: u32) -> u32 {
    super::lock()
        .windows
        .windows
        .get(&hwnd)
        .map_or(0, |w| w.style)
}

/// A window's child windows (creation order) and their rects in its client coordinates.
fn children_of(hwnd: u32) -> Vec<(u32, RECT)> {
    super::lock()
        .windows
        .windows
        .iter()
        .filter(|(_, w)| w.style & WS_CHILD != 0 && w.parent == hwnd)
        .map(|(&h, w)| (h, w.rect))
        .collect()
}

/// The top-level windows, topmost first: the legacy host window, then the table's (the most
/// recently created on top, as wnd.rs's z-order).
fn top_levels() -> Vec<u32> {
    let st = super::lock();
    let mut v: Vec<u32> = host_hwnd_in(&st)
        .filter(|&h| is_legacy_host_in(&st, h))
        .into_iter()
        .collect();
    v.extend(
        st.windows
            .windows
            .iter()
            .rev()
            .filter(|(_, w)| w.style & WS_CHILD == 0)
            .map(|(&h, _)| h),
    );
    v
}

fn update_of(hwnd: u32) -> Update {
    super::lock()
        .windows
        .updates
        .get(&hwnd)
        .copied()
        .unwrap_or_default()
}

fn set_update_in(st: &mut super::State, hwnd: u32, u: Update) {
    let was = st
        .windows
        .updates
        .get(&hwnd)
        .is_some_and(Update::needs_repaint);
    if u == Update::default() {
        st.windows.updates.remove(&hwnd);
    } else {
        st.windows.updates.insert(hwnd, u);
    }
    if !was && u.needs_repaint() {
        st.message_queue.mark_paint_needed();
    }
}

fn set_update(hwnd: u32, u: Update) {
    set_update_in(&mut super::lock(), hwnd, u);
}

/// A window is gone: its paint state goes with it.
pub fn forget(hwnd: u32) {
    super::lock().windows.updates.remove(&hwnd);
}

/// Invalidate `hwnd` (the whole window + children) when the caller already holds `user32::lock()`.
pub(crate) fn invalidate_all_in(st: &mut super::State, hwnd: u32) {
    redraw_window_in(
        st,
        hwnd,
        None,
        RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
    );
}

fn redraw_window_in(st: &mut super::State, hwnd: u32, area: Option<RECT>, mut flags: u32) {
    // crop_region_to_win_rect: nothing for a hidden window.
    if !is_visible_in(st, hwnd) {
        return;
    }
    let client = if st.windows.windows.contains_key(&hwnd) {
        super::wnd::client_size_in(&st.windows, hwnd)
    } else if is_legacy_host_in(st, hwnd) {
        st.window
            .as_ref()
            .map(|w| (w.width as i32, w.height as i32))
    } else {
        None
    }
    .map(|(w, h)| RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    });
    let Some(client) = client else {
        return;
    };
    let area = area.map_or(client, |r| intersect(&r, &client));
    let mut u = st.windows.updates.get(&hwnd).copied().unwrap_or_default();
    let minimized = is_minimized_in(&st.windows, hwnd);
    if minimized {
        // No update region (one from before would outlast every ValidateRect, the client
        // area being empty): only the internal paint below.
        u.rect = RECT::default();
        u.erase = false;
        u.delayed_erase = false;
    } else if flags & RDW_INVALIDATE != 0 {
        if !is_empty(&area) {
            u.rect = union(&u.rect, &area);
            if flags & RDW_ERASE != 0 {
                u.erase = true;
            }
        }
    } else if flags & RDW_VALIDATE != 0 && !is_empty(&u.rect) {
        u.rect = subtract(&u.rect, &area);
        if is_empty(&u.rect) {
            // set_update_region(win, NULL) drops the erase state with the region.
            u.rect = RECT::default();
            u.erase = false;
            u.delayed_erase = false;
        }
        if flags & RDW_NOERASE != 0 {
            u.erase = false;
            u.delayed_erase = false;
        }
    }
    if flags & RDW_INTERNALPAINT != 0 {
        u.internal = true;
    } else if flags & RDW_NOINTERNALPAINT != 0 {
        u.internal = false;
    }
    set_update_in(st, hwnd, u);

    let style = st.windows.windows.get(&hwnd).map_or(0, |w| w.style);
    if flags & RDW_NOCHILDREN != 0 || minimized {
        return;
    }
    if style & WS_CLIPCHILDREN != 0 && flags & RDW_ALLCHILDREN == 0 {
        return;
    }
    if is_empty(&area) {
        return;
    }
    if flags & RDW_INVALIDATE != 0 {
        flags |= RDW_FRAME | RDW_ERASE;
    }
    let children: Vec<(u32, RECT)> = st
        .windows
        .windows
        .iter()
        .filter(|(_, w)| w.style & WS_CHILD != 0 && w.parent == hwnd)
        .map(|(&h, w)| (h, w.rect))
        .collect();
    for (child, rect) in children {
        if !is_empty(&intersect(&area, &rect)) {
            redraw_window_in(
                st,
                child,
                Some(offset(
                    &area,
                    rect.left.wrapping_neg(),
                    rect.top.wrapping_neg(),
                )),
                flags,
            );
        }
    }
}

/// server/window.c redraw_window: `area` (client coordinates; None: the whole window) is
/// added to or taken from the update region, then the children it covers follow (unless
/// RDW_NOCHILDREN, a minimized window, or WS_CLIPCHILDREN without RDW_ALLCHILDREN).
fn redraw_window(hwnd: u32, area: Option<RECT>, flags: u32) {
    redraw_window_in(&mut super::lock(), hwnd, area, flags);
}

/// The window, then its descendants depth-first: the order Wine repaints a subtree in.
fn subtree(hwnd: u32) -> Vec<u32> {
    let mut out = vec![hwnd];
    let mut i = 0;
    while let Some(&h) = out.get(i) {
        if out.len() > 4096 {
            break;
        }
        out.extend(children_of(h).into_iter().map(|(c, _)| c));
        i = i.saturating_add(1);
    }
    out
}

/// dlls/win32u/dce.c NtUserRedrawWindow (and redraw_window_rects): a null window is the
/// desktop, whose children are every top-level window; an invalid one is FALSE with
/// ERROR_INVALID_WINDOW_HANDLE. A rect is ordered first (order_rect), and an empty one changes
/// nothing; a valid GDI region applies each of its rectangles (empty region changes nothing).
// provenance: wine-port dlls/win32u/dce.c NtUserRedrawWindow (LGPL-2.1-or-later)
pub fn redraw(ctx: &mut Context, hwnd: u32, rect: Option<RECT>, hrgn: u32, flags: u32) -> bool {
    let desktop = hwnd == 0 || hwnd == super::DESKTOP_HWND;
    if !desktop && !super::wnd::is_window(hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    enum Area {
        Whole,
        Empty,
        Rects(Vec<RECT>),
    }
    let area = if hrgn != 0 {
        let rgn = match crate::gdi32::lock()
            .objects
            .get(crate::gdi32::HGDIOBJ::from_raw(hrgn))
        {
            Some(crate::gdi32::Object::Region(r)) => Some(r.rects.clone()),
            _ => None,
        };
        match rgn {
            Some(rects) if rects.is_empty() => Area::Empty,
            Some(rects) => Area::Rects(rects),
            None => return false,
        }
    } else if let Some(r) = rect {
        let ordered = RECT {
            left: r.left.min(r.right),
            top: r.top.min(r.bottom),
            right: r.left.max(r.right),
            bottom: r.top.max(r.bottom),
        };
        if is_empty(&ordered) {
            Area::Empty
        } else {
            Area::Rects(vec![ordered])
        }
    } else {
        Area::Whole
    };
    match area {
        Area::Empty => {
            // (An empty rect or NULLREGION: the server crops it to nothing.)
        }
        Area::Whole => {
            if desktop {
                // The desktop has no update region of its own here; its children follow unless
                // RDW_NOCHILDREN (the desktop clips its children: only with RDW_ALLCHILDREN).
                if flags & RDW_NOCHILDREN == 0 && flags & RDW_ALLCHILDREN != 0 {
                    let child_flags = if flags & RDW_INVALIDATE != 0 {
                        flags | RDW_FRAME | RDW_ERASE
                    } else {
                        flags
                    };
                    for top in top_levels() {
                        redraw_window(top, None, child_flags);
                    }
                }
            } else {
                redraw_window(hwnd, None, flags);
            }
        }
        Area::Rects(rects) => {
            if desktop {
                if flags & RDW_NOCHILDREN == 0 && flags & RDW_ALLCHILDREN != 0 {
                    let child_flags = if flags & RDW_INVALIDATE != 0 {
                        flags | RDW_FRAME | RDW_ERASE
                    } else {
                        flags
                    };
                    for top in top_levels() {
                        for r in &rects {
                            redraw_window(top, Some(*r), child_flags);
                        }
                    }
                }
            } else {
                for r in &rects {
                    redraw_window(hwnd, Some(*r), flags);
                }
            }
        }
    }
    let roots = if desktop { top_levels() } else { vec![hwnd] };
    if flags & RDW_UPDATENOW != 0 {
        for root in roots {
            update_now(ctx, root, flags);
        }
    } else if flags & RDW_ERASENOW != 0 {
        for root in roots {
            erase_now(ctx, root, flags);
        }
    }
    true
}

/// Invalidate a whole window and its children, erasing (an expose, or a window shown):
/// Wine's RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN.
pub fn invalidate_all(hwnd: u32) {
    redraw_window(
        hwnd,
        None,
        RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
    );
}

/// A child window was hidden: the part of its parent it covered is exposed, so invalidated and
/// erased there (Wine: server/window.c set_window_pos's exposed region, redraw_window of the
/// parent with RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN).
pub fn expose_in_parent(hwnd: u32) {
    let Some((parent, rect, style)) = super::lock()
        .windows
        .windows
        .get(&hwnd)
        .map(|w| (w.parent, w.rect, w.style))
    else {
        return;
    };
    if style & WS_CHILD != 0 {
        redraw_window(
            parent,
            Some(rect),
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        );
    }
}

/// Send WM_ERASEBKGND with a DC of the window if its erase is pending: dce.c send_erase. An
/// unhandled one (0) leaves the erase to the painter (BeginPaint's fErase).
fn send_erase(ctx: &mut Context, hwnd: u32, hdc: Option<u32>) -> bool {
    let mut u = update_of(hwnd);
    let mut need_erase = u.delayed_erase;
    if u.erase {
        u.erase = false;
        set_update(hwnd, u);
        if !is_empty(&u.rect) {
            let dc = hdc.unwrap_or_else(|| super::GetDC(ctx, HWND::from_raw(hwnd)).to_raw());
            need_erase = super::wnd::send_to_window(ctx, hwnd, WM_ERASEBKGND, dc, 0) == 0;
            if hdc.is_none() {
                super::ReleaseDC(ctx, HWND::from_raw(hwnd), crate::gdi32::HDC::from_raw(dc));
            }
        }
    }
    need_erase
}

/// dce.c erase_now: each window of the subtree with an erase pending gets its WM_ERASEBKGND;
/// one left unhandled is erased by its painter (PAINT_DELAYED_ERASE).
fn erase_now(ctx: &mut Context, hwnd: u32, flags: u32) {
    let windows = if flags & RDW_NOCHILDREN != 0 {
        vec![hwnd]
    } else {
        subtree(hwnd)
    };
    for h in windows {
        if is_visible(h) && !is_minimized(h) && update_of(h).erase {
            let need = send_erase(ctx, h, None);
            let mut u = update_of(h);
            u.delayed_erase = need && !is_empty(&u.rect);
            set_update(h, u);
        }
    }
}

/// dce.c update_now: WM_PAINT, sent, to each window of the subtree needing one (parents
/// first), until none does or one wasn't validated by its WM_PAINT (no endless loop).
fn update_now(ctx: &mut Context, hwnd: u32, flags: u32) {
    let mut prev = None;
    for _ in 0..4096 {
        let windows = if flags & RDW_NOCHILDREN != 0 {
            vec![hwnd]
        } else {
            subtree(hwnd)
        };
        let Some(h) = windows
            .into_iter()
            .find(|&h| is_visible(h) && paint_due_in(&super::lock(), h))
        else {
            break;
        };
        if prev == Some(h) {
            break;
        }
        prev = Some(h);
        let mut u = update_of(h);
        u.internal = false;
        set_update(h, u);
        super::wnd::send_to_window(ctx, h, WM_PAINT, 0, 0);
    }
}

/// server/window.c find_window_to_repaint: the first visible window needing a WM_PAINT,
/// searching the top-level windows topmost first and, under one that doesn't need it, its
/// children; its internal-paint flag is cleared.
pub fn window_to_repaint() -> Option<u32> {
    window_to_repaint_in(None)
}

/// Whether `h` is `ancestor` or a child window under it (caller holds `user32::lock()`).
pub(crate) fn is_self_or_descendant_in(ws: &super::Windows, ancestor: u32, h: u32) -> bool {
    let mut p = h;
    for _ in 0..64 {
        if p == ancestor {
            return true;
        }
        match ws.windows.get(&p) {
            Some(w) if w.style & WS_CHILD != 0 => p = w.parent,
            _ => return false,
        }
    }
    false
}

/// Whether `h` is `ancestor` or a child window under it (server/window.c is_child_window,
/// following the parents of child windows).
pub fn is_self_or_descendant(ancestor: u32, h: u32) -> bool {
    is_self_or_descendant_in(&super::lock().windows, ancestor, h)
}

fn top_levels_in(st: &super::State) -> Vec<u32> {
    let mut v: Vec<u32> = host_hwnd_in(st)
        .filter(|&h| is_legacy_host_in(st, h))
        .into_iter()
        .collect();
    v.extend(
        st.windows
            .windows
            .iter()
            .rev()
            .filter(|(_, w)| w.style & WS_CHILD == 0)
            .map(|(&h, _)| h),
    );
    v
}

fn find_repaint_in(st: &super::State, h: u32) -> Option<u32> {
    if !is_visible_in(st, h) {
        return None;
    }
    if paint_due_in(st, h) {
        return Some(h);
    }
    if st.windows.windows.get(&h).map_or(0, |w| w.style) & WS_MINIMIZE != 0 {
        return None;
    }
    let children: Vec<u32> = st
        .windows
        .windows
        .iter()
        .filter(|(_, w)| w.style & WS_CHILD != 0 && w.parent == h)
        .map(|(&c, _)| c)
        .collect();
    children.into_iter().find_map(|c| find_repaint_in(st, c))
}

/// Whether a visible window needs painting (caller holds `user32::lock()`).
pub(crate) fn has_window_to_repaint_in(st: &super::State) -> bool {
    !st.windows.updates.is_empty()
        && top_levels_in(st)
            .into_iter()
            .any(|h| find_repaint_in(st, h).is_some())
}

/// Whether a visible window needs painting, as window_to_repaint finds it, without taking
/// its internal paint (GetQueueStatus and MsgWaitForMultipleObjects only look: Wine's wake bit
/// is the queue's paint count, the internal paint is cleared when WM_PAINT is fetched).
pub fn has_window_to_repaint() -> bool {
    has_window_to_repaint_in(&super::lock())
}

/// window_to_repaint_in when the caller already holds `user32::lock()`.
pub(crate) fn window_to_repaint_in_state(
    st: &mut super::State,
    parent: Option<u32>,
) -> Option<u32> {
    if st.windows.updates.is_empty() {
        return None;
    }
    let h = top_levels_in(st)
        .into_iter()
        .find_map(|top| find_repaint_in(st, top))?;
    if parent.is_some_and(|parent| !is_self_or_descendant_in(&st.windows, parent, h)) {
        return None;
    }
    let mut u = st.windows.updates.get(&h).copied().unwrap_or_default();
    u.internal = false;
    set_update_in(st, h, u);
    Some(h)
}

/// server/window.c find_window_to_repaint: the first visible window needing a WM_PAINT,
/// searching the top-level windows topmost first and, under one that doesn't need it, its
/// children; its internal-paint flag is cleared. With a parent, only a window that is it or one
/// of its descendants (otherwise none, a child isn't repainted before its parent).
pub fn window_to_repaint_in(parent: Option<u32>) -> Option<u32> {
    window_to_repaint_in_state(&mut super::lock(), parent)
}

/// dce.c NtUserBeginPaint's work: the update region is taken (validated), its box clipped to
/// the client area, and the erase sent if due. (hdc, rcPaint, fErase); None for no window.
pub fn begin_paint(ctx: &mut Context, hwnd: u32) -> Option<(u32, RECT, bool)> {
    let Some(client) = client_rect(hwnd) else {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return None;
    };
    let u = update_of(hwnd);
    let rect = intersect(&u.rect, &client);
    // The DC's visible area is the update region (dce.rs; send_erase's DCX_INTERSECTRGN).
    let hdc = super::dce::begin_paint_dc(ctx, hwnd, rect).to_raw();
    let erase = if is_empty(&rect) {
        u.delayed_erase
    } else {
        send_erase(ctx, hwnd, Some(hdc))
    };
    // UPDATE_PAINT | UPDATE_INTERNALPAINT: the region and the internal paint are consumed.
    forget(hwnd);
    Some((hdc, rect, erase))
}

/// dce.c NtUserGetUpdateRect: the update box in client coordinates (empty with none); with
/// `erase`, the pending WM_ERASEBKGND is sent. TRUE while an update region remains. An
/// invalid window is FALSE (ERROR_INVALID_WINDOW_HANDLE).
pub fn get_update_rect(ctx: &mut Context, hwnd: u32, erase: bool) -> Option<(RECT, bool)> {
    let Some(client) = client_rect(hwnd) else {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return None;
    };
    if is_minimized(hwnd) {
        return Some((RECT::default(), false));
    }
    let rect = intersect(&update_of(hwnd).rect, &client);
    if erase && update_of(hwnd).erase {
        let need = send_erase(ctx, hwnd, None);
        let mut u = update_of(hwnd);
        u.delayed_erase = need && !is_empty(&u.rect);
        set_update(hwnd, u);
    }
    let still = !is_empty(&intersect(&update_of(hwnd).rect, &client));
    Some((rect, still))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(l: i32, t: i32, rt: i32, b: i32) -> RECT {
        RECT {
            left: l,
            top: t,
            right: rt,
            bottom: b,
        }
    }

    #[test]
    fn box_arithmetic() {
        assert_eq!(
            union(&r(10, 10, 20, 20), &r(20, 20, 30, 30)),
            r(10, 10, 30, 30)
        );
        assert_eq!(
            subtract(&r(0, 0, 10, 10), &r(-5, -5, 50, 50)),
            RECT::default()
        );
        assert_eq!(subtract(&r(0, 0, 10, 10), &r(0, 0, 10, 4)), r(0, 4, 10, 10));
        assert_eq!(
            subtract(&r(0, 0, 10, 10), &r(6, -1, 11, 11)),
            r(0, 0, 6, 10)
        );
        assert_eq!(subtract(&r(0, 0, 10, 10), &r(2, 2, 4, 4)), r(0, 0, 10, 10));
        assert!(is_empty(&intersect(&r(0, 0, 5, 5), &r(5, 5, 9, 9))));
    }
}
