//! GDI regions (HRGN): CreateRectRgn, SetRectRgn, CombineRgn, GetRegionData, RectInRegion,
//! as Wine's dlls/win32u/region.c keeps them (crate::region::Region: the canonical
//! band-sorted rectangles). Storm (StarCraft) builds its dirty-rectangle lists with them.
// provenance-default: wine-informed dlls/win32u/region.c

use runtime::Context;

use crate::{
    Ptr, RECT,
    gdi32::{self, HGDIOBJ, Object},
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
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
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

/// Wine: dlls/win32u/region.c NtGdiEqualRgn: TRUE when both handles are regions with identical
/// canonical rectangle sets; FALSE if either is not a region or they differ.
#[win32_derive::dllexport]
pub fn EqualRgn(_ctx: &mut Context, hrgn1: HRGN, hrgn2: HRGN) -> bool {
    let gdi = gdi32::lock();
    match (gdi.objects.get(hrgn1), gdi.objects.get(hrgn2)) {
        (Some(Object::Region(r1)), Some(Object::Region(r2))) => r1 == r2,
        _ => false,
    }
}

/// Wine: dlls/win32u/region.c NtGdiGetRegionData: 0 for a handle that isn't a region; the
/// size the RGNDATA needs when `lpRgnData` is NULL; 0 when `nCount` is less than that; else
/// the RGNDATA stored and its size.
#[win32_derive::dllexport(nolock)]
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

/// Wine: dlls/win32u/region.c NtGdiPtInRegion: TRUE when `(x, y)` lies inside one of the
/// region's rectangles; FALSE for a non-region handle or an empty region.
#[win32_derive::dllexport]
pub fn PtInRegion(_ctx: &mut Context, hrgn: HRGN, x: i32, y: i32) -> bool {
    let Some(r) = region(hrgn) else {
        return false;
    };
    r.contains(x, y)
}

/// Wine: dlls/win32u/region.c NtGdiRectInRegion: TRUE when the rectangle (put in order)
/// overlaps one of the region's rectangles, or, an empty one included, has its top-left corner
/// in the region while overlapping its extents (not an intersection: an empty rectangle inside
/// the region is TRUE). FALSE for a handle that isn't a region.
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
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

/// Wine: dlls/win32u/region.c NtGdiOffsetRgn / REGION_OffsetRegion: ERROR (0) for a non-region
/// handle; otherwise shifts every rectangle in the region by (x, y) (wrapping 32-bit addition,
/// matching Wine's C `INT` arithmetic) and returns its type.
#[win32_derive::dllexport]
pub fn OffsetRgn(_ctx: &mut Context, hrgn: HRGN, x: i32, y: i32) -> i32 {
    let mut gdi = gdi32::lock();
    let Some(Object::Region(r)) = gdi.objects.get_mut(hrgn) else {
        return RGN_ERROR;
    };
    if r.rects.is_empty() {
        return NULLREGION;
    }
    for rc in &mut r.rects {
        rc.left = rc.left.wrapping_add(x);
        rc.top = rc.top.wrapping_add(y);
        rc.right = rc.right.wrapping_add(x);
        rc.bottom = rc.bottom.wrapping_add(y);
    }
    region_type(r)
}

/// Wine: dlls/win32u/painting.c NtGdiFillRgn / PaintRgn, dlls/win32u/dibdrv/graphics.c
/// dibdrv_PaintRgn: fills the region with the DC's currently selected brush under the DC's ROP2
/// and clip region; FALSE for an unknown DC or non-region handle.
#[win32_derive::dllexport]
pub fn PaintRgn(ctx: &mut Context, hdc: super::HDC, hrgn: HRGN) -> bool {
    let Some(r) = region(hrgn) else {
        return false;
    };
    let (mapping, rop2, pixels) = {
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        (dc.mapping, dc.rop2(), dc.bitmap().pixels)
    };
    if r.rects.is_empty() {
        return true;
    }
    if pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "PaintRgn into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    for rc in &r.rects {
        let a = mapping.lp_to_dp(crate::POINT {
            x: rc.left,
            y: rc.top,
        });
        let b = mapping.lp_to_dp(crate::POINT {
            x: rc.right,
            y: rc.bottom,
        });
        let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
        let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
        if x0 < x1 && y0 < y1 {
            super::bounds::add_clipped_bounds(
                hdc,
                RECT {
                    left: x0,
                    top: y0,
                    right: x1,
                    bottom: y1,
                },
            );
            super::fill::fill_rect(&mut ctx.memory, hdc, (x0, y0, x1, y1), rop2);
        }
    }
    true
}

/// The i32s at `addr`, little-endian (None: not all in guest memory).
fn guest_i32s(ctx: &Context, addr: u32, n: usize) -> Option<Vec<i32>> {
    let bytes = crate::guest::bytes(&ctx.memory, addr, n.checked_mul(4)?)?;
    Some(
        bytes
            .chunks(4)
            .map(|w| {
                let mut b = [0u8; 4];
                for (d, s) in b.iter_mut().zip(w) {
                    *d = *s;
                }
                i32::from_le_bytes(b)
            })
            .collect(),
    )
}

/// Wine: dlls/gdi32/objects.c ExtCreateRegion (NULL data: 0, ERROR_INVALID_PARAMETER) ->
/// dlls/win32u/region.c NtGdiExtCreateRegion: a dwSize under sizeof(RGNDATAHEADER) is 0 with the
/// error untouched; another iType is only warned about; nCount rectangles at Buffer (offset 32),
/// the empty ones skipped, OR'd together; with an XFORM each rectangle's corners go through it
/// and are filled as a WINDING polygon (polygon_rgn_wine.rs). Windows, unlike Wine, refuses a
/// `count` under sizeof(RGNDATAHEADER) with ERROR_INVALID_PARAMETER (dlls/gdi32/tests/clipping.c
/// 225-231, todo_wine), and one under sizeof(RGNDATAHEADER) + nCount * sizeof(RECT) with NULL
/// and the error untouched (clipping.c 266-271, todo_wine: Wine doesn't check it).
#[win32_derive::dllexport(nolock)]
pub fn ExtCreateRegion(ctx: &mut Context, lpx: u32, nCount: u32, lpData: u32) -> HRGN {
    const HEADER: u32 = 32; // sizeof(RGNDATAHEADER)
    if lpData == 0 || nCount < HEADER {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return HRGN::null();
    }
    let Some(head) = guest_i32s(ctx, lpData, 8) else {
        crate::guest::bad_pointer("ExtCreateRegion", lpData);
        return HRGN::null();
    };
    let rect_count = head.get(2).map_or(0, |&n| n as u32 as usize);
    let len = rect_count
        .checked_mul(16)
        .and_then(|n| n.checked_add(HEADER as usize));
    if len.is_none_or(|len| (nCount as usize) < len) {
        return HRGN::null(); // Windows: the buffer is short of nCount rectangles
    }
    let Some(bytes) = len.and_then(|len| crate::guest::bytes(&ctx.memory, lpData, len)) else {
        crate::guest::bad_pointer("ExtCreateRegion", lpData);
        return HRGN::null();
    };
    let Some(plain) = Region::from_rgndata(bytes) else {
        return HRGN::null(); // dwSize too small: no error set (Wine)
    };
    let r = if lpx == 0 {
        plain
    } else {
        let Some(xf) = guest_i32s(ctx, lpx, 6) else {
            crate::guest::bad_pointer("ExtCreateRegion", lpx);
            return HRGN::null();
        };
        let xf = [0, 1, 2, 3, 4, 5].map(|i| f32::from_bits(xf.get(i).map_or(0, |&v| v as u32)));
        let Some(words) = guest_i32s(
            ctx,
            lpData.wrapping_add(HEADER),
            rect_count.saturating_mul(4),
        ) else {
            return HRGN::null();
        };
        let rects: Vec<RECT> = words
            .chunks(4)
            .map(|w| RECT {
                left: w.first().copied().unwrap_or(0),
                top: w.get(1).copied().unwrap_or(0),
                right: w.get(2).copied().unwrap_or(0),
                bottom: w.get(3).copied().unwrap_or(0),
            })
            .collect();
        super::polygon_rgn_wine::transformed_rects(&rects, &xf)
    };
    gdi32::lock().objects.add(Object::Region(r))
}

/// Wine: dlls/gdi32/objects.c CreatePolyPolygonRgn -> dlls/win32u/painting.c NtGdiPolyPolyDraw
/// (NtGdiPolyPolygonRgn) -> dlls/win32u/region.c create_polypolygon_region
/// (polygon_rgn_wine.rs): `nCount` polygons of `lpPolyCounts` points each from `lppt`, filled
/// ALTERNATE (any mode but WINDING) or WINDING. Polygons of fewer than 3 distinct rows make an
/// empty region, not NULL. NULL when the counts or a point aren't in guest memory.
#[win32_derive::dllexport(nolock)]
pub fn CreatePolyPolygonRgn(
    ctx: &mut Context,
    lppt: u32,
    lpPolyCounts: u32,
    nCount: i32,
    iMode: i32,
) -> HRGN {
    let n = usize::try_from(nCount).unwrap_or(0);
    let Some(counts) = guest_i32s(ctx, lpPolyCounts, n) else {
        crate::guest::bad_pointer("CreatePolyPolygonRgn", lpPolyCounts);
        return HRGN::null();
    };
    polypolygon(ctx, lppt, &counts, iMode)
}

/// Wine: dlls/gdi32/objects.c CreatePolygonRgn: CreatePolyPolygonRgn of the one polygon.
#[win32_derive::dllexport(nolock)]
pub fn CreatePolygonRgn(ctx: &mut Context, lppt: u32, cPoints: i32, iMode: i32) -> HRGN {
    polypolygon(ctx, lppt, &[cPoints], iMode)
}

fn polypolygon(ctx: &mut Context, lppt: u32, counts: &[i32], mode: i32) -> HRGN {
    let mem = &ctx.memory;
    let pt = |i: isize| {
        let off = u32::try_from(i).ok()?.checked_mul(8)?;
        let [x, y] = guest_i32s_mem(mem, lppt.checked_add(off)?)?;
        Some(crate::POINT { x, y })
    };
    let r = match super::polygon_rgn_wine::polypolygon_region(counts, mode, pt) {
        Ok(r) => r,
        Err(super::polygon_rgn_wine::Refused::BadPoint) => {
            crate::guest::bad_pointer("CreatePolyPolygonRgn", lppt);
            return HRGN::null();
        }
        // Wine: create_polypolygon_region's alloc_region fails: NULL.
        Err(super::polygon_rgn_wine::Refused::TooBig) => return HRGN::null(),
    };
    gdi32::lock().objects.add(Object::Region(r))
}

/// One POINT's two i32s at `addr`.
fn guest_i32s_mem(mem: &runtime::Memory, addr: u32) -> Option<[i32; 2]> {
    let b = crate::guest::bytes(mem, addr, 8)?;
    let x = i32::from_le_bytes(b.get(0..4)?.try_into().ok()?);
    let y = i32::from_le_bytes(b.get(4..8)?.try_into().ok()?);
    Some([x, y])
}
