// SPDX-License-Identifier: LGPL-2.1-or-later
//! Device context entries (DCEs): which DC GetDC/GetDCEx/BeginPaint hand out for a window and
//! what it shows. As Wine's (dlls/win32u/dce.c): a CS_OWNDC window keeps one DC of its own, a
//! CS_CLASSDC class shares one between its windows, and other windows borrow a cache DC that
//! ReleaseDC disables (its attributes reset unless DCX_NORESETATTRS) and the next GetDC of the
//! same window may hand out again. A DCE's visible rectangle is its window's client area, cut by
//! a GetDCEx clip region (DCX_INTERSECTRGN), by BeginPaint's update box, or for a CS_PARENTDC
//! window (DCX_PARENTCLIP) the parent's client area.
//!
//! Where we do less than Wine (faked): the visible area is a rectangle, not a region (an
//! excluded region only empties it when it covers it), and every window DC still draws into the
//! host window's pixels from their top-left corner (window.rs GetDC).
// provenance-default: wine-port dlls/win32u/dce.c NtUserGetDCEx, release_dc, NtUserWindowFromDC, free_dce, NtUserScrollWindowEx (LGPL-2.1-or-later)

use std::sync::Mutex;

use runtime::Context;

use super::{DESKTOP_HWND, HWND};
use crate::{
    RECT,
    gdi32::{self, DC, HDC},
};

pub const DCX_WINDOW: u32 = 0x0000_0001;
pub const DCX_CACHE: u32 = 0x0000_0002;
pub const DCX_NORESETATTRS: u32 = 0x0000_0004;
pub const DCX_CLIPCHILDREN: u32 = 0x0000_0008;
pub const DCX_CLIPSIBLINGS: u32 = 0x0000_0010;
pub const DCX_PARENTCLIP: u32 = 0x0000_0020;
pub const DCX_EXCLUDERGN: u32 = 0x0000_0040;
pub const DCX_INTERSECTRGN: u32 = 0x0000_0080;
pub const DCX_USESTYLE: u32 = 0x0001_0000;

const CS_OWNDC: u32 = 0x0020;
const CS_CLASSDC: u32 = 0x0040;
const CS_PARENTDC: u32 = 0x0080;
const WS_CLIPCHILDREN: u32 = 0x0200_0000;
const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Cache,
    /// CS_OWNDC: the window's own.
    Own(u32),
    /// CS_CLASSDC: the class's (ClassInfo::id).
    Class(u32),
}

struct Dce {
    hdc: HDC,
    kind: Kind,
    /// The window it is for (0: released by the window's destruction, or an unused cache DCE).
    hwnd: u32,
    /// In use: a cache DCE between GetDC and ReleaseDC (own and class DCEs always are).
    in_use: bool,
    /// DCX_* flags it was got with (dce->flags).
    flags: u32,
    /// The GetDCEx region (DCX_INTERSECTRGN / DCX_EXCLUDERGN), which the DCE owns.
    clip_rgn: u32,
    /// BeginPaint's update box (client coordinates) while painting.
    paint: Option<RECT>,
    /// A disabled (released) cache DC, out of gdi32's table so it fails every call.
    disabled: Option<DC>,
    /// The visible rectangle (client coordinates) and the client rectangle it was computed for
    /// (gdi32 clip.rs vis_rect); None: the client area.
    vis: Option<(RECT, RECT)>,
    /// Made for the desktop window (a screen DC): reused for the desktop only, as a window's
    /// DC draws into the window's pixels.
    screen: bool,
}

static DCES: Mutex<Vec<Dce>> = Mutex::new(Vec::new());

fn dces() -> std::sync::MutexGuard<'static, Vec<Dce>> {
    DCES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The window's style and its class's (id, style); None for no window in the table.
fn styles(hwnd: u32) -> Option<(u32, u32, u32)> {
    let st = super::lock();
    let ws = &st.windows;
    let w = ws.windows.get(&hwnd)?;
    let (id, cstyle) = ws
        .classes
        .iter()
        .find(|c| c.id == w.class)
        .map(|c| (c.id, c.style))
        .unwrap_or((0, 0));
    Some((w.style, id, cstyle))
}

fn parent_of(hwnd: u32) -> u32 {
    super::lock()
        .windows
        .windows
        .get(&hwnd)
        .map(|w| w.parent)
        .unwrap_or(0)
}

fn intersect(a: &RECT, b: &RECT) -> RECT {
    let r = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    if r.left >= r.right || r.top >= r.bottom {
        RECT::default()
    } else {
        r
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

/// The client rectangle of `hwnd` on the screen.
fn client_on_screen(hwnd: u32) -> Option<RECT> {
    let (x, y) = super::wnd::client_offset(hwnd)?;
    let c = super::client_rect_of(HWND::from_raw(hwnd));
    Some(offset(&c, x, y))
}

/// Whether DCX_CLIPCHILDREN or DCX_CLIPSIBLINGS would cut something out of `hwnd`'s visible
/// area: a visible child, or a visible sibling over its client area (what is faked).
fn clips_another(hwnd: u32, flags: u32) -> bool {
    let visible = |h: u32| styles(h).is_some_and(|s| s.0 & WS_VISIBLE != 0);
    let Some(mine) = client_on_screen(hwnd) else {
        return false;
    };
    let overlaps = |h: u32| {
        client_on_screen(h).is_some_and(|r| {
            let i = intersect(&r, &mine);
            i.left < i.right && i.top < i.bottom
        })
    };
    (flags & DCX_CLIPCHILDREN != 0 && super::wnd::children(hwnd).into_iter().any(visible))
        || (flags & DCX_CLIPSIBLINGS != 0
            && super::wnd::children(parent_of(hwnd))
                .into_iter()
                .any(|h| h != hwnd && visible(h) && overlaps(h)))
}

/// Wine: update_visible_region: the DCE's visible rectangle (client coordinates of its window).
/// None: the client area as it is (gdi32 clip.rs vis_rect).
fn visible_rect(dce: &Dce) -> Option<RECT> {
    let hwnd = dce.hwnd;
    if hwnd == 0 || hwnd == DESKTOP_HWND {
        return None;
    }
    let client = super::client_rect_of(HWND::from_raw(hwnd));
    let (x, y) = super::wnd::client_offset(hwnd).unwrap_or((0, 0));
    let mut vis = client;
    let mut changed = false;
    if dce.flags & DCX_PARENTCLIP != 0 {
        // The parent's client area, cut by each ancestor's (get_visible_region with
        // DCX_PARENTCLIP: the parent's visible region), in this window's client coordinates.
        let mut p = parent_of(hwnd);
        let mut area: Option<RECT> = None;
        while p != 0 && p != DESKTOP_HWND {
            let Some(r) = client_on_screen(p) else { break };
            area = Some(match area {
                None => r,
                Some(a) => intersect(&a, &r),
            });
            p = parent_of(p);
        }
        if let Some(a) = area {
            vis = offset(&a, x.wrapping_neg(), y.wrapping_neg());
            changed = true;
        }
    } else if let Some(paint) = dce.paint {
        // BeginPaint's update clip. A CS_PARENTDC window's paint DC keeps the parent's area
        // (Windows; Wine has it as todo_wine in tests/dce.c test_begin_paint).
        vis = intersect(&vis, &paint);
        changed = true;
    }
    if dce.clip_rgn != 0 {
        let rgn = match gdi32::lock()
            .objects
            .get(gdi32::HGDIOBJ::from_raw(dce.clip_rgn))
        {
            Some(gdi32::Object::Region(r)) => Some(r.bounds()),
            _ => None,
        };
        if let Some(b) = rgn {
            // The region is in screen coordinates.
            let b = offset(&b, x.wrapping_neg(), y.wrapping_neg());
            if dce.flags & DCX_INTERSECTRGN != 0 {
                vis = intersect(&vis, &b);
                changed = true;
            } else if dce.flags & DCX_EXCLUDERGN != 0 {
                if intersect(&vis, &b) == vis {
                    vis = RECT::default();
                    changed = true;
                } else {
                    crate::faked::faked!(
                        "user32",
                        "GetDCEx(DCX_EXCLUDERGN): a region that doesn't cover the visible area isn't cut out of it"
                    );
                }
            }
        }
    }
    changed.then_some(vis)
}

/// Recomputes the DCE's visible rectangle and points its DC at its window (dc.hwnd).
fn update_visible_region(dce: &mut Dce) {
    let client = super::client_rect_of(HWND::from_raw(dce.hwnd));
    dce.vis = visible_rect(dce).map(|v| (v, client));
    if let Some(dc) = gdi32::lock().dcs.get_mut(dce.hdc) {
        dc.hwnd = gdi_hwnd(dce.hwnd);
    }
}

/// The window gdi32 sees a DCE's DC drawing into: none for the desktop's (GetDC(NULL) is a
/// screen DC, as main had it: OpenGL pixel formats and clip.rs treat it as no window's).
fn gdi_hwnd(hwnd: u32) -> u32 {
    if hwnd == DESKTOP_HWND { 0 } else { hwnd }
}

/// gdi32 clip.rs vis_rect: the visible rectangle of a DCE's DC while its window's client
/// rectangle is the one it was computed for (a resized window's DC is dirty: invalidate_dce).
pub(crate) fn vis_rect(hdc: HDC, client: RECT) -> Option<RECT> {
    dces()
        .iter()
        .find(|d| d.hdc == hdc)
        .and_then(|d| d.vis)
        .and_then(|(v, at)| (at == client).then_some(v))
}

fn delete_rgn(ctx: &mut Context, rgn: u32) {
    if rgn != 0 {
        gdi32::DeleteObject(ctx, gdi32::HGDIOBJ::from_raw(rgn));
    }
}

/// A new DC for `hwnd` (window.rs: the window's pixels, or a display DC).
fn new_dc(ctx: &mut Context, hwnd: u32) -> HDC {
    super::window::new_window_dc(ctx, hwnd)
}

/// A DC's pixels follow its window's (a resized host window has new pixels).
fn refresh_pixels(ctx: &mut Context, hdc: HDC, hwnd: u32) {
    super::window::refresh_window_dc(ctx, hdc, hwnd);
}

/// Wine: NtUserGetDCEx. 0 for a window that doesn't exist.
pub fn get_dc_ex(ctx: &mut Context, hwnd: u32, clip_rgn: u32, mut flags: u32) -> HDC {
    let hwnd = if hwnd == 0 { DESKTOP_HWND } else { hwnd };
    let desktop = hwnd == DESKTOP_HWND;
    let info = styles(hwnd);
    if !desktop && info.is_none() && !super::window_exists(hwnd) {
        return HDC::null();
    }
    let (style, class_id, class_style) = info.unwrap_or((0, 0, 0));

    // fixup flags
    if flags & (DCX_WINDOW | DCX_PARENTCLIP) != 0 {
        flags |= DCX_CACHE;
    }
    if flags & DCX_USESTYLE != 0 {
        flags &= !(DCX_CLIPCHILDREN | DCX_CLIPSIBLINGS | DCX_PARENTCLIP);
        if style & WS_CLIPSIBLINGS != 0 {
            flags |= DCX_CLIPSIBLINGS;
        }
        if flags & DCX_WINDOW == 0 {
            if class_style & CS_PARENTDC != 0 {
                flags |= DCX_PARENTCLIP;
            }
            if style & WS_CLIPCHILDREN != 0 && style & WS_MINIMIZE == 0 {
                flags |= DCX_CLIPCHILDREN;
            }
        }
    }
    if flags & DCX_WINDOW != 0 {
        flags &= !DCX_CLIPCHILDREN;
    }
    let parent = parent_of(hwnd);
    if parent == 0 || parent == DESKTOP_HWND {
        flags = (flags & !DCX_PARENTCLIP) | DCX_CLIPSIBLINGS;
    }
    if flags & (DCX_CLIPSIBLINGS | DCX_CLIPCHILDREN) != 0 {
        flags &= !DCX_PARENTCLIP;
    }
    if flags & DCX_PARENTCLIP != 0 {
        let parent_style = styles(parent).map(|s| s.0).unwrap_or(0);
        if style & WS_VISIBLE != 0 && parent_style & WS_VISIBLE != 0 {
            flags &= !DCX_CLIPCHILDREN;
            if parent_style & WS_CLIPSIBLINGS != 0 {
                flags |= DCX_CLIPSIBLINGS;
            }
        }
    }
    if flags & (DCX_CLIPCHILDREN | DCX_CLIPSIBLINGS) != 0 && clips_another(hwnd, flags) {
        crate::faked::faked!(
            "user32",
            "GetDCEx(DCX_CLIPCHILDREN/DCX_CLIPSIBLINGS): children and siblings aren't cut out of the visible area"
        );
    }
    const CLIP_FLAGS: u32 = DCX_PARENTCLIP | DCX_CLIPSIBLINGS | DCX_CLIPCHILDREN | DCX_WINDOW;
    const USER_FLAGS: u32 = CLIP_FLAGS | DCX_NORESETATTRS;

    // The window's own or class DCE (get_window_dce), made on first use.
    let window_kind = if desktop {
        None
    } else if class_style & CS_CLASSDC != 0 {
        Some(Kind::Class(class_id))
    } else if class_style & CS_OWNDC != 0 {
        Some(Kind::Own(hwnd))
    } else {
        None
    };

    let mut list = dces();
    let mut regions_to_delete = Vec::new();
    let mut update = true;
    let mut freshly_created = false;
    let index = match window_kind.filter(|_| flags & DCX_CACHE == 0) {
        Some(kind) => {
            let i = match list.iter().position(|d| d.kind == kind) {
                Some(i) => i,
                None => {
                    drop(list);
                    let hdc = new_dc(ctx, hwnd);
                    freshly_created = true;
                    list = dces();
                    list.push(Dce {
                        hdc,
                        kind,
                        hwnd,
                        in_use: true,
                        flags: 0,
                        clip_rgn: 0,
                        paint: None,
                        disabled: None,
                        vis: None,
                        screen: desktop,
                    });
                    list.len().saturating_sub(1)
                }
            };
            flags |= DCX_NORESETATTRS;
            let Some(d) = list.get_mut(i) else {
                return HDC::null();
            };
            if d.hwnd != hwnd {
                // (Wine: "we should free dce->clip_rgn here, but Windows apparently doesn't".)
                d.flags &= !(DCX_EXCLUDERGN | DCX_INTERSECTRGN);
                d.clip_rgn = 0;
                d.paint = None;
            } else {
                update = false;
            }
            i
        }
        None => {
            // A cache DCE: an unused one last used by this window with the same clip flags,
            // else an empty one, else a new one.
            let mut found = None;
            let mut empty = None;
            for (i, d) in list.iter().enumerate() {
                if d.kind != Kind::Cache || d.in_use || d.screen != desktop {
                    continue;
                }
                if d.hwnd == 0 {
                    empty.get_or_insert(i);
                } else if d.hwnd == hwnd && (d.flags ^ flags) & CLIP_FLAGS == 0 {
                    found = Some(i);
                    break;
                }
            }
            if found.is_some() {
                update = false;
            }
            match found.or(empty) {
                Some(i) => {
                    let Some(d) = list.get_mut(i) else {
                        return HDC::null();
                    };
                    d.in_use = true;
                    // Enabled again (DCHF_ENABLEDC): back into gdi32's table.
                    if let Some(dc) = d.disabled.take() {
                        gdi32::lock().dcs.set(d.hdc, dc);
                        gdi32::unpark_selections(d.hdc);
                    }
                    i
                }
                None => usize::MAX,
            }
        }
    };
    // A reused entry whose DC is gone (deleted behind our back) is dropped for a new one.
    let index = if list
        .get(index)
        .is_some_and(|d| gdi32::lock().dcs.get(d.hdc).is_some())
    {
        index
    } else {
        if index < list.len() {
            list.remove(index);
            update = true;
        }
        match window_kind.filter(|_| flags & DCX_CACHE == 0) {
            Some(kind) => {
                drop(list);
                let hdc = new_dc(ctx, hwnd);
                list = dces();
                list.push(Dce {
                    hdc,
                    kind,
                    hwnd,
                    in_use: true,
                    flags: DCX_NORESETATTRS,
                    clip_rgn: 0,
                    paint: None,
                    disabled: None,
                    vis: None,
                    screen: desktop,
                });
                list.len().saturating_sub(1)
            }
            None => {
                drop(list);
                let hdc = new_dc(ctx, hwnd);
                list = dces();
                list.push(Dce {
                    hdc,
                    kind: Kind::Cache,
                    hwnd,
                    in_use: true,
                    flags: DCX_CACHE,
                    clip_rgn: 0,
                    paint: None,
                    disabled: None,
                    vis: None,
                    screen: desktop,
                });
                list.len().saturating_sub(1)
            }
        }
    };

    let Some(d) = list.get_mut(index) else {
        return HDC::null();
    };
    if flags & (DCX_INTERSECTRGN | DCX_EXCLUDERGN) != 0 {
        // A changed extra clip region replaces (deletes) the old one.
        if d.clip_rgn != clip_rgn || (flags ^ d.flags) & (DCX_INTERSECTRGN | DCX_EXCLUDERGN) != 0 {
            if d.clip_rgn != 0 && d.clip_rgn != clip_rgn {
                regions_to_delete.push(d.clip_rgn);
            }
            d.flags &= !(DCX_EXCLUDERGN | DCX_INTERSECTRGN);
            d.clip_rgn = 0;
        }
        d.clip_rgn = clip_rgn;
        d.flags |= flags & (DCX_INTERSECTRGN | DCX_EXCLUDERGN);
        update = true;
    }
    d.hwnd = hwnd;
    d.flags = (d.flags & !USER_FLAGS) | (flags & USER_FLAGS);
    let hdc = d.hdc;
    // A DC whose window changed size is dirty (invalidate_dce): recomputed.
    let client = super::client_rect_of(HWND::from_raw(hwnd));
    let dirty = d.vis.is_some_and(|(_, at)| at != client)
        || gdi32::lock()
            .dcs
            .get(hdc)
            .is_some_and(|dc| dc.hwnd != gdi_hwnd(hwnd));
    if dirty {
        d.paint = None;
        update = true;
    }
    if update {
        update_visible_region(d);
    }
    drop(list);
    for r in regions_to_delete {
        delete_rgn(ctx, r);
    }
    refresh_pixels(ctx, hdc, hwnd);
    if desktop && let Some(dc) = gdi32::lock().dcs.get_mut(hdc) {
        dc.display = true;
    }
    // Wine: dlls/win32u/dce.c get_dc_ex / reset_dc_defaults: apply WS_EX_LAYOUTRTL (0x400000)
    // to cache DCs and freshly created own/class DCs.
    const WS_EX_LAYOUTRTL: u32 = 0x0040_0000;
    const LAYOUT_RTL: u32 = 1;
    let rtl = super::wnd::with_window(HWND::from_raw(hwnd), |w| w.ex_style & WS_EX_LAYOUTRTL != 0)
        .unwrap_or(false);
    if flags & DCX_NORESETATTRS == 0 {
        gdi32::SetLayout(ctx, hdc, if rtl { LAYOUT_RTL } else { 0 });
    } else if freshly_created && rtl {
        gdi32::SetLayout(ctx, hdc, LAYOUT_RTL);
    }
    hdc
}

/// Wine: release_dc. FALSE for a DC that isn't a DCE in use.
pub fn release_dc(ctx: &mut Context, hdc: HDC, end_paint: bool) -> bool {
    let mut list = dces();
    let Some(d) = list
        .iter_mut()
        .find(|d| d.hdc == hdc && d.in_use && d.hwnd != 0)
    else {
        return false;
    };
    let mut rgn = 0;
    if end_paint || d.kind == Kind::Cache {
        // delete_clip_rgn, and the paint box goes with the painting.
        rgn = std::mem::take(&mut d.clip_rgn);
        d.flags &= !(DCX_EXCLUDERGN | DCX_INTERSECTRGN);
        d.paint = None;
        // What is left (a CS_PARENTDC window's parent clip) stays for the DC's next use.
        let client = super::client_rect_of(HWND::from_raw(d.hwnd));
        d.vis = visible_rect(d).map(|v| (v, client));
    }
    if d.flags & DCX_NORESETATTRS == 0 {
        // DCHF_RESETDC: the DC's attributes go back to a new DC's.
        reset_dc(hdc);
    }
    if d.kind == Kind::Cache {
        d.in_use = false;
        // DCHF_DISABLEDC: out of gdi32's table, so every call on it fails until it is got again.
        d.disabled = disable(&mut gdi32::lock(), hdc, d.hwnd);
    }
    drop(list);
    delete_rgn(ctx, rgn);
    true
}

/// DCHF_DISABLEDC: takes a cache DC out of gdi32's table. gdi32 still maps it to its window
/// (dc_hwnd: SwapBuffers and wglMakeCurrent on a released DC, as gdi32 release_dc does).
fn disable(gdi: &mut gdi32::Lock, hdc: HDC, hwnd: u32) -> Option<DC> {
    let dc = gdi.dcs.remove(hdc)?;
    // Wine keeps the disabled DC and its selcount: what it holds stays alive.
    gdi32::park_selections(hdc, &dc);
    let raw = hdc.to_raw();
    gdi.released.retain(|&(h, _)| h != raw);
    if gdi.released.len() >= 64 {
        gdi.released.pop_front();
    }
    gdi.released.push_back((raw, hwnd));
    Some(dc)
}

/// DCHF_RESETDC: a new DC's attributes, keeping the pixels and the window.
fn reset_dc(hdc: HDC) {
    gdi32::forget_dc_clip(hdc);
    // (The selected palette and the SaveDC levels go too, as a new DC has none.)
    gdi32::forget_dc_palette(hdc);
    gdi32::forget_dc_levels(hdc);
    let mut gdi = gdi32::lock();
    if let Some(dc) = gdi.dcs.get_mut(hdc) {
        let mut fresh = DC::new(dc.bitmap.0, dc.bitmap.1.clone());
        fresh.hwnd = dc.hwnd;
        fresh.display = dc.display;
        *dc = fresh;
    }
}

/// BeginPaint's DC: the window's DC, its visible area cut to the update box.
pub fn begin_paint_dc(ctx: &mut Context, hwnd: u32, update: RECT) -> HDC {
    let hdc = get_dc_ex(ctx, hwnd, 0, DCX_USESTYLE);
    let mut list = dces();
    if let Some(d) = list.iter_mut().find(|d| d.hdc == hdc) {
        d.paint = Some(update);
        update_visible_region(d);
    }
    hdc
}

/// Wine: NtUserWindowFromDC: the DCE's window (0 for a disabled or unknown DC).
pub fn window_from_dc(hdc: HDC) -> u32 {
    dces()
        .iter()
        .find(|d| d.hdc == hdc && d.disabled.is_none())
        .map_or(0, |d| d.hwnd)
}

/// Wine: dlls/win32u/dc.c DC_DeleteObject with dce.c delete_dce: what DeleteDC answers without
/// deleting, Some(true) for an own or class DC (delete_dce refuses, the DC stays) and
/// Some(false) for a released cache DC (get_dc_ptr finds no disabled DC); None for a DC to
/// delete: not a DCE, or a cache DC in use, whose entry goes.
pub(crate) fn delete_dce(hdc: HDC) -> Option<bool> {
    let mut list = dces();
    let i = list.iter().position(|d| d.hdc == hdc)?;
    let d = list.get(i)?;
    if d.disabled.is_some() {
        // A released cache DC: get_dc_ptr finds no DC (dc->attr->disabled), FALSE.
        return Some(false);
    }
    if d.kind != Kind::Cache {
        // DC_DeleteObject: delete_dce refuses, the DC stays, DeleteDC is TRUE.
        log::warn!(
            "DeleteDC({:#x}): an application tried to delete an owned DC",
            hdc.to_raw()
        );
        return Some(true);
    }
    list.remove(i);
    None
}

/// How many DC entries there are (tests: WM_PAINT doesn't leak them).
#[cfg(test)]
pub(crate) fn dce_count() -> usize {
    dces().len()
}

/// Whether `hdc` is one of the DCEs (ReleaseDC of anything else is FALSE).
pub fn is_dce(hdc: HDC) -> bool {
    dces().iter().any(|d| d.hdc == hdc)
}

/// Wine: free_dce for an unregistered class: deletes its CS_CLASSDC entry and underlying GDI DC.
pub fn forget_class(class_id: u32) {
    let mut removed = Vec::new();
    let mut list = dces();
    list.retain_mut(|d| {
        if d.kind == Kind::Class(class_id) {
            removed.push((d.hdc, std::mem::take(&mut d.clip_rgn)));
            return false;
        }
        true
    });
    drop(list);
    let mut gdi = gdi32::lock();
    for (hdc, rgn) in removed {
        gdi.release_dc(hdc);
        if rgn != 0 {
            gdi.objects.remove(gdi32::HGDIOBJ::from_raw(rgn));
        }
    }
}

/// Wine: free_dce for a destroyed window: its own DC is deleted, a class DC it holds is let
/// go (it keeps its attributes), and cache DCs it holds are released and disabled.
pub fn forget_window(hwnd: u32) {
    let mut own = Vec::new();
    let mut rgns = Vec::new();
    let mut list = dces();
    list.retain_mut(|d| {
        if d.kind == Kind::Own(hwnd) {
            own.push((d.hdc, std::mem::take(&mut d.clip_rgn)));
            return false;
        }
        if d.hwnd == hwnd {
            d.hwnd = 0;
            d.paint = None;
            d.vis = None;
            // The window's GetDCEx region goes with it (release_dc's delete_clip_rgn), not to
            // the entry's next window.
            rgns.push(std::mem::take(&mut d.clip_rgn));
            d.flags &= !(DCX_EXCLUDERGN | DCX_INTERSECTRGN);
            let mut gdi = gdi32::lock();
            if let Some(dc) = gdi.dcs.get_mut(d.hdc) {
                dc.hwnd = 0;
            }
            if d.kind == Kind::Cache && d.in_use {
                d.in_use = false;
                d.disabled = disable(&mut gdi, d.hdc, hwnd);
            }
        }
        true
    });
    drop(list);
    let mut gdi = gdi32::lock();
    for (hdc, rgn) in own {
        gdi.release_dc(hdc);
        rgns.push(rgn);
    }
    for rgn in rgns {
        if rgn != 0 {
            gdi.objects.remove(gdi32::HGDIOBJ::from_raw(rgn));
        }
    }
}

/// Wine: dlls/win32u/dce.c NtUserGetDCEx.
#[win32_derive::dllexport(nolock)]
pub fn GetDCEx(ctx: &mut Context, hWnd: HWND, hrgnClip: u32, flags: u32) -> HDC {
    get_dc_ex(ctx, hWnd.to_raw(), hrgnClip, flags)
}

/// Wine: dlls/win32u/dce.c NtUserWindowFromDC.
#[win32_derive::dllexport(nolock)]
pub fn WindowFromDC(_ctx: &mut Context, hDC: HDC) -> HWND {
    HWND::from_raw(window_from_dc(hDC))
}

pub const SW_SCROLLCHILDREN: u32 = 0x0001;
pub const SW_INVALIDATE: u32 = 0x0002;
pub const SW_ERASE: u32 = 0x0004;
pub const SW_NODCCACHE: u32 = 0x0008;

/// `a` less `b` as a bounding box: what of `a` the rectangle `b` doesn't cover.
fn subtract_box(a: &RECT, b: &RECT) -> RECT {
    let i = intersect(a, b);
    if i == RECT::default() {
        return *a;
    }
    if i == *a {
        return RECT::default();
    }
    let mut r = *a;
    if i.left == a.left && i.right == a.right {
        // Covered across: the leftover is above or below.
        if i.top == a.top {
            r.top = i.bottom;
        } else if i.bottom == a.bottom {
            r.bottom = i.top;
        }
    } else if i.top == a.top && i.bottom == a.bottom {
        if i.left == a.left {
            r.left = i.right;
        } else if i.right == a.right {
            r.right = i.left;
        }
    }
    r
}

/// Wine: dlls/win32u/dce.c NtUserScrollWindowEx (and NtUserScrollDC's update area): what the
/// scroll uncovers inside the clip rectangle is the update area returned; with SW_NODCCACHE the
/// rectangles are in the window DC's logical units. Faked (main's ScrollWindow behaviour): the
/// pixels aren't moved; the whole scrolled area is invalidated so the window repaints it, the
/// window's pending update region isn't scrolled, and children aren't moved
/// (SW_SCROLLCHILDREN). NULLREGION or SIMPLEREGION: whether the window had an update region.
pub fn scroll_window_ex(
    ctx: &mut Context,
    hwnd: u32,
    dx: i32,
    dy: i32,
    rect: Option<RECT>,
    clip: Option<RECT>,
    flags: u32,
) -> (i32, RECT) {
    const NULLREGION: i32 = 1;
    const SIMPLEREGION: i32 = 2;
    crate::faked::faked!(
        "user32",
        "ScrollWindowEx: the pixels aren't moved; the whole scrolled area is invalidated and repainted"
    );
    let rdw = if flags & SW_ERASE != 0 && flags & SW_INVALIDATE != 0 {
        super::paint::RDW_INVALIDATE | super::paint::RDW_ERASE
    } else {
        super::paint::RDW_INVALIDATE
    };
    let client = super::client_rect_of(HWND::from_raw(hwnd));
    let cliprc = clip.map_or(client, |c| intersect(&client, &c));
    let rc = rect.map_or(client, |r| intersect(&client, &r));
    let had_update = super::paint::get_update_rect(ctx, hwnd, false).is_some_and(|(_, u)| u);
    let retval = if had_update { SIMPLEREGION } else { NULLREGION };
    if cliprc == RECT::default() || (dx == 0 && dy == 0) {
        return (retval, RECT::default());
    }
    let dcx = if flags & SW_NODCCACHE != 0 {
        0
    } else {
        DCX_CACHE
    };
    let hdc = get_dc_ex(ctx, hwnd, 0, dcx);
    // NtUserScrollDC: the rectangles are logical units of the DC.
    let mapping = gdi32::lock().dcs.get(hdc).map(|dc| dc.mapping.clone());
    let to_device = |r: RECT| -> RECT {
        let Some(m) = &mapping else { return r };
        let a = m.lp_to_dp(crate::POINT {
            x: r.left,
            y: r.top,
        });
        let b = m.lp_to_dp(crate::POINT {
            x: r.right,
            y: r.bottom,
        });
        RECT {
            left: a.x.min(b.x),
            top: a.y.min(b.y),
            right: a.x.max(b.x),
            bottom: a.y.max(b.y),
        }
    };
    let (rc, cliprc) = if flags & SW_NODCCACHE != 0 {
        (to_device(rc), to_device(cliprc))
    } else {
        (rc, cliprc)
    };
    release_dc(ctx, hdc, false);
    // The scrolled area: the scroll rectangle within the clip; what the scrolled bits cover
    // of it stays valid.
    let area = intersect(&rc, &cliprc);
    let moved = intersect(&offset(&area, dx, dy), &area);
    let update = subtract_box(&area, &moved);
    // (Faked: with no pixels moved, all of the scrolled area repaints, whatever the flags.)
    if area != RECT::default() {
        super::paint::redraw(ctx, hwnd, Some(area), 0, rdw);
    }
    (retval, update)
}

/// Wine: dlls/win32u/dce.c NtUserScrollWindowEx.
#[win32_derive::dllexport(nolock)]
pub fn ScrollWindowEx(
    ctx: &mut Context,
    hWnd: HWND,
    dx: i32,
    dy: i32,
    prcScroll: crate::Ptr<RECT>,
    prcClip: crate::Ptr<RECT>,
    hrgnUpdate: u32,
    prcUpdate: crate::Ptr<RECT>,
    flags: u32,
) -> i32 {
    if !super::wnd::is_window(hWnd.to_raw()) {
        // (is_window_drawable fails: nothing is scrolled.)
        return 1; // NULLREGION
    }
    let rect = prcScroll.read(&ctx.memory);
    let clip = prcClip.read(&ctx.memory);
    let (ret, update) = scroll_window_ex(ctx, hWnd.to_raw(), dx, dy, rect, clip, flags);
    if prcUpdate.addr != 0 && prcUpdate.write(&mut ctx.memory, update).is_none() {
        crate::guest::bad_pointer("ScrollWindowEx", prcUpdate.addr);
    }
    if hrgnUpdate != 0
        && let Some(gdi32::Object::Region(r)) = gdi32::lock()
            .objects
            .get_mut(gdi32::HGDIOBJ::from_raw(hrgnUpdate))
    {
        *r = crate::region::Region::from_rect(update);
    }
    ret
}
