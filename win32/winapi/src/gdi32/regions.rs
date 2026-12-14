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

/// Wine: dlls/win32u/region.c NtGdiGetRgnBox: the region's bounding box and its type; ERROR
/// for a handle that isn't a region (nothing written).
#[win32_derive::dllexport]
pub fn GetRgnBox(ctx: &mut Context, hrgn: HRGN, lprc: Ptr<RECT>) -> i32 {
    let Some(r) = region(hrgn) else {
        return RGN_ERROR;
    };
    if lprc.write(&mut ctx.memory, r.bounds()).is_none() {
        crate::guest::bad_pointer("GetRgnBox", lprc.addr);
        return RGN_ERROR;
    }
    region_type(&r)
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

/// Wine: dlls/win32u/region.c NtGdiRectInRegion: TRUE when the rectangle (put in order)
/// overlaps one of the region's rectangles, or, an empty one included, has its top-left corner
/// in the region while overlapping its extents (not an intersection: an empty rectangle inside
/// the region is TRUE). FALSE for a handle that isn't a region.
#[win32_derive::dllexport]
pub fn RectInRegion(ctx: &mut Context, hrgn: HRGN, lprect: Ptr<RECT>) -> bool {
    let Some(r) = region(hrgn) else {
        return false;
    };
    let Some(rc) = lprect.read(&ctx.memory) else {
        crate::guest::bad_pointer("RectInRegion", lprect.addr);
        return false;
    };
    let (left, right) = (rc.left.min(rc.right), rc.left.max(rc.right));
    let (top, bottom) = (rc.top.min(rc.bottom), rc.top.max(rc.bottom));
    let overlaps = |c: &RECT| c.left < right && left < c.right && c.top < bottom && top < c.bottom;
    if r.rects.is_empty() {
        return false;
    }
    r.rects.iter().any(overlaps) || (r.contains(left, top) && overlaps(&r.bounds()))
}

/// Wine: dlls/win32u/region.c NtGdiGetRgnBox: ERROR (0) for a handle that isn't a region;
/// else the region's extents (all 0 when empty) and its type.
#[win32_derive::dllexport]
pub fn GetRgnBox(ctx: &mut Context, hrgn: HRGN, lprc: Ptr<RECT>) -> i32 {
    let Some(r) = region(hrgn) else {
        return RGN_ERROR;
    };
    if lprc.write(&mut ctx.memory, r.bounds()).is_none() {
        crate::guest::bad_pointer("GetRgnBox", lprc.addr);
        return RGN_ERROR;
    }
    region_type(&r)
}
