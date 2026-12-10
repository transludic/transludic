//! GDI regions (HRGN): CreateRectRgn, SetRectRgn, CombineRgn, GetRegionData, RectInRegion,
//! as Wine's dlls/win32u/region.c keeps them (crate::region::Region: the canonical
//! band-sorted rectangles). Storm (StarCraft) builds its dirty-rectangle lists with them.
// provenance-default: wine-informed dlls/win32u/region.c

use runtime::Context;

use crate::{
    Ptr, RECT,
    gdi32::{self, HDC, HGDIOBJ, Object},
    region::{Region, RgnOp},
};

pub type HRGN = HGDIOBJ;

/// CombineRgn's and the region functions' results (wingdi.h).
pub const RGN_ERROR: i32 = 0; // ERROR
pub const NULLREGION: i32 = 1;
pub const SIMPLEREGION: i32 = 2;
pub const COMPLEXREGION: i32 = 3;

/// Wine: dlls/win32u/region.c get_region_type.
pub(crate) fn region_type(r: &Region) -> i32 {
    match r.rects.len() {
        0 => NULLREGION,
        1 => SIMPLEREGION,
        _ => COMPLEXREGION,
    }
}

fn region(h: HRGN) -> Option<Region> {
    match gdi32::lock().objects.get(h) {
        Some(Object::Region(r)) => Some(r.clone()),
        _ => None,
    }
}

/// Wine: dlls/win32u/region.c NtGdiCreateRectRgn (NtGdiSetRectRgn orders the coordinates).
#[win32_derive::dllexport]
pub fn CreateRectRgn(_ctx: &mut Context, x1: i32, y1: i32, x2: i32, y2: i32) -> HRGN {
    let r = Region::from_rect_ordered(RECT {
        left: x1,
        top: y1,
        right: x2,
        bottom: y2,
    });
    gdi32::lock().objects.add(Object::Region(r))
}

/// Wine: dlls/win32u/region.c NtGdiSetRectRgn: the region becomes the (ordered) rectangle;
/// FALSE for a handle that isn't a region.
#[win32_derive::dllexport]
pub fn SetRectRgn(_ctx: &mut Context, hrgn: HRGN, x1: i32, y1: i32, x2: i32, y2: i32) -> bool {
    let mut gdi = gdi32::lock();
    let Some(Object::Region(r)) = gdi.objects.get_mut(hrgn) else {
        return false;
    };
    *r = Region::from_rect_ordered(RECT {
        left: x1,
        top: y1,
        right: x2,
        bottom: y2,
    });
    true
}

/// Wine: dlls/win32u/region.c NtGdiCombineRgn: ERROR unless the destination and the first
/// source are regions (and the second, for a mode other than RGN_COPY) and the mode is one of
/// RGN_AND..RGN_COPY; else the destination's new type.
#[win32_derive::dllexport]
pub fn CombineRgn(
    _ctx: &mut Context,
    hrgnDst: HRGN,
    hrgnSrc1: HRGN,
    hrgnSrc2: HRGN,
    mode: i32,
) -> i32 {
    const RGN_COPY: i32 = 5;
    if region(hrgnDst).is_none() {
        return RGN_ERROR;
    }
    let Some(a) = region(hrgnSrc1) else {
        return RGN_ERROR;
    };
    let result = if mode == RGN_COPY {
        a
    } else {
        let op = match mode {
            1 => RgnOp::And,
            2 => RgnOp::Or,
            3 => RgnOp::Xor,
            4 => RgnOp::Diff,
            _ => return RGN_ERROR,
        };
        let Some(b) = region(hrgnSrc2) else {
            return RGN_ERROR;
        };
        a.combine(&b, op)
    };
    let kind = region_type(&result);
    if let Some(Object::Region(d)) = gdi32::lock().objects.get_mut(hrgnDst) {
        *d = result;
    }
    kind
}

/// Wine: dlls/win32u/region.c NtGdiGetRegionData: 0 for a handle that isn't a region; the
/// size the RGNDATA needs when `lpRgnData` is NULL; 0 when `nCount` is less than that; else
/// the RGNDATA stored and its size.
#[win32_derive::dllexport]
pub fn GetRegionData(ctx: &mut Context, hrgn: HRGN, nCount: u32, lpRgnData: u32) -> u32 {
    let Some(r) = region(hrgn) else {
        return 0;
    };
    let data = r.rgndata();
    let size = u32::try_from(data.len()).unwrap_or(u32::MAX);
    if lpRgnData == 0 {
        return size;
    }
    if nCount < size {
        return 0;
    }
    if !crate::guest::write_user(&mut ctx.memory, lpRgnData, &data) {
        crate::guest::bad_pointer("GetRegionData", lpRgnData);
        return 0;
    }
    size
}

// provenance: wine-port dlls/win32u/region.c NtGdiRectInRegion (lines 997-1033) (LGPL-2.1-or-later)
/// Wine: dlls/win32u/region.c NtGdiRectInRegion: the rectangle (put in order) against the
/// region's bands, as Wine walks them; FALSE for a handle that isn't a region.
#[win32_derive::dllexport]
pub fn RectInRegion(ctx: &mut Context, hrgn: HRGN, lprect: Ptr<RECT>) -> bool {
    let Some(r) = region(hrgn) else {
        return false;
    };
    let Some(rc) = lprect.read(&ctx.memory) else {
        crate::guest::bad_pointer("RectInRegion", lprect.addr);
        return false;
    };
    // Wine's walk (not an intersection: an empty rectangle inside the region is TRUE): the
    // extents overlap, then the rectangle's top-left corner is in the region, or a rectangle of
    // it overlaps.
    let (left, right) = (rc.left.min(rc.right), rc.left.max(rc.right));
    let (top, bottom) = (rc.top.min(rc.bottom), rc.top.max(rc.bottom));
    let e = r.bounds();
    if r.rects.is_empty() || !(e.right > left && e.left < right && e.bottom > top && e.top < bottom)
    {
        return false;
    }
    if r.contains(left, top) {
        return true;
    }
    for c in &r.rects {
        if c.bottom <= top {
            continue;
        }
        if c.top >= bottom {
            break;
        }
        if c.right <= left {
            continue;
        }
        if c.left >= right {
            continue;
        }
        return true;
    }
    false
}

/// SelectObject of a region: SelectClipRgn's answer (the region's type) without clipping
/// (faked: drawing here isn't clipped). Wine: dlls/gdi32/objects.c SelectObject ->
/// NtGdiExtSelectClipRgn(RGN_COPY).
pub(crate) fn select_region(hdc: HDC, r: &Region) -> HGDIOBJ {
    let _ = hdc;
    crate::faked::faked!(
        "gdi32",
        "SelectObject of a region (SelectClipRgn): drawing isn't clipped"
    );
    HGDIOBJ::from_raw(region_type(r) as u32)
}
