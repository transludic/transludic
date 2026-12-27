// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// rop2_pixel's ROP2 table and the rop2_modes test carry data from Wine
// (dlls/win32u/dibdrv/objects.c, LGPL-2.1-or-later); the rest is Apache-2.0.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::sync::Arc;

use runtime::Context;

use crate::{
    HANDLE, POINT, Ptr,
    gdi32::{self, Bitmap, COLORREF, HBITMAP, HGDIOBJ, HPEN, Pen, State},
};

pub type HDC = HANDLE;

/// How many released window DCs keep naming their window (Wine's DCE cache holds a few too).
const RELEASED_KEPT: usize = 64;

impl State {
    pub fn new_memory_dc(&mut self, bitmap: Bitmap) -> HDC {
        let (hbitmap, bitmap) = self.new_bitmap_handle(bitmap);
        let mut dc = DC::new(hbitmap, bitmap);
        dc.own_bitmap = hbitmap;
        self.dcs.add(dc)
    }

    /// Free a DC new_memory_dc made, with the bitmap object it made (a surface's GetDC and
    /// ReleaseDC pair otherwise leaves one per call). A window DC keeps naming its window.
    // provenance: wine-informed dlls/win32u/dce.c release_dc
    pub fn release_dc(&mut self, hdc: HDC) {
        let mut hwnd = 0;
        if let Some(dc) = self.dcs.remove(hdc) {
            super::forget_dc_palette(hdc);
            super::metafile::forget_meta_dc(hdc);
            super::forget_dc_levels(hdc);
            hwnd = dc.hwnd;
            if !dc.own_bitmap.is_null() {
                self.objects.remove(dc.own_bitmap);
            }
        }
        let raw = hdc.to_raw();
        self.released.retain(|&(h, _)| h != raw);
        if hwnd != 0 {
            if self.released.len() >= RELEASED_KEPT {
                self.released.pop_front();
            }
            self.released.push_back((raw, hwnd));
        }
    }

    /// The window a DC draws to: 0 for a memory DC, the window of a window DC (also after
    /// ReleaseDC, as Wine's), None for a handle that isn't a DC.
    // Wine: dlls/win32u/dce.c NtUserWindowFromDC (a released DCE keeps its hwnd)
    // provenance: wine-informed dlls/win32u/dce.c NtUserWindowFromDC
    pub fn dc_hwnd(&self, hdc: HDC) -> Option<u32> {
        if let Some(dc) = self.dcs.get(hdc) {
            return Some(dc.hwnd);
        }
        let raw = hdc.to_raw();
        self.released
            .iter()
            .rev()
            .find(|&&(h, _)| h == raw)
            .map(|&(_, w)| w)
    }
}

pub struct DC {
    /// Store the HBITMAP as well as the Bitmap itself so that when it is switched via SelectObject we can return it.
    pub bitmap: (HBITMAP, Arc<Bitmap>),
    pub pen: (HPEN, Pen),
    rop2: R2,
    /// SetPolyFillMode's mode (ALTERNATE or WINDING) and SetBrushOrgEx's brush origin. Nothing here
    /// fills polygons or tiles hatched/pattern brushes yet, so they are only kept and answered.
    /// Wine: dlls/win32u/dc.c set_initial_dc_state (ALTERNATE, 0,0).
    pub(crate) poly_fill_mode: i32,
    /// SetArcDirection's direction (AD_COUNTERCLOCKWISE or AD_CLOCKWISE), for Arc, RoundRect and
    /// Rectangle (stroke.rs). Wine: dlls/win32u/dc.c set_initial_dc_state
    /// (AD_COUNTERCLOCKWISE).
    pub(crate) arc_direction: i32,
    pub(crate) brush_org: POINT,
    pub(crate) pos: POINT,
    /// The selected font (null: the stock SYSTEM_FONT, a DC's default), and it realised
    /// (text.rs realize), dropped when another is selected.
    pub font: HGDIOBJ,
    pub(crate) realized: Option<super::text::DcFont>,
    /// COLORREFs, BkMode and TextAlign: Wine dlls/win32u/dc.c set_initial_dc_state's defaults
    /// (black text, a white OPAQUE background, TA_LEFT | TA_TOP).
    pub text_color: u32,
    pub bk_color: u32,
    pub bk_mode: i32,
    pub text_align: u32,
    /// SetTextCharacterExtra's spacing, and SetTextJustification's extra pixels for each break
    /// character with the remainder spread one by one over the first breaks. Wine: win32u/dc.c
    /// set_initial_dc_state (all 0), font.c NtGdiSetTextJustification.
    pub char_extra: i32,
    pub break_extra: i32,
    pub break_rem: i32,
    /// The window a window DC (GetDC, BeginPaint) draws into: drawing marks its pixels dirty.
    pub hwnd: u32,
    /// The bitmap object new_memory_dc made for this DC, freed with it (release_dc).
    pub(crate) own_bitmap: HBITMAP,
    /// The mapping mode and the window/viewport origins and extents (mapping.rs).
    pub mapping: super::Mapping,
    /// A DC of the display (CreateDC("DISPLAY"), GetDC(NULL)): OBJ_DC, not OBJ_MEMDC.
    pub display: bool,
    /// The miter limit (Wine: dlls/win32u/dc.c set_initial_dc_state, 10.0).
    pub miter_limit: f32,
    /// SetStretchBltMode's mode, which StretchBlt shrinks by (Wine: dlls/win32u/dc.c
    /// set_initial_dc_state, BLACKONWHITE).
    pub stretch_mode: i32,
    /// SetMapperFlags' font mapper flags (Wine: dlls/win32u/dc.c set_initial_dc_state, 0).
    pub(crate) mapper_flags: u32,
    /// SetColorAdjustment / GetColorAdjustment (24-byte COLORADJUSTMENT, default identity).
    pub(crate) color_adjustment: [u8; 24],
    /// The selected brush; null is the stock WHITE_BRUSH, a new DC's (Wine: dlls/win32u/dc.c
    /// set_initial_dc_state, GetStockObject(WHITE_BRUSH)). PatBlt fills with it (fill.rs).
    pub(crate) brush: HGDIOBJ,
    /// SetBoundsRect's accumulated bounds (device units; bounds.rs) and whether drawing adds to
    /// them. Wine: dlls/win32u/dc.c alloc_dc_ptr (reset_bounds, disabled).
    pub(crate) bounds: crate::RECT,
    pub(crate) bounds_enabled: bool,
    /// A metafile DC's recorder (CreateMetaFile, CreateEnhMetaFile: metafile.rs); None for others.
    pub(crate) meta: Option<Box<super::metafile::Recorder>>,
    /// The states SaveDC kept, oldest first (`saved[n]` is the one level n + 1 saved).
    pub(crate) saved: Vec<SavedState>,
}

/// What SaveDC keeps and RestoreDC brings back. Wine: dlls/win32u/dc.c NtGdiRestoreDC (the
/// attributes, then the bitmap, brush, font and pen selected again). (The palette and the path
/// aren't kept: SaveDC's faked! says so.)
#[derive(Clone)]
pub(crate) struct SavedState {
    pub(crate) bitmap: (HBITMAP, Arc<Bitmap>),
    pen: (HPEN, Pen),
    rop2: R2,
    poly_fill_mode: i32,
    arc_direction: i32,
    brush_org: POINT,
    pos: POINT,
    font: HGDIOBJ,
    realized: Option<super::text::DcFont>,
    text_color: u32,
    bk_color: u32,
    bk_mode: i32,
    text_align: u32,
    char_extra: i32,
    break_extra: i32,
    break_rem: i32,
    mapping: super::Mapping,
    stretch_mode: i32,
    mapper_flags: u32,
    color_adjustment: [u8; 24],
    brush: HGDIOBJ,
}

impl DC {
    /// SaveDC: the state the new level keeps.
    pub(crate) fn save_state(&mut self) {
        let s = SavedState {
            bitmap: self.bitmap.clone(),
            pen: self.pen.clone(),
            rop2: self.rop2,
            poly_fill_mode: self.poly_fill_mode,
            arc_direction: self.arc_direction,
            brush_org: self.brush_org,
            pos: self.pos,
            font: self.font,
            realized: self.realized.clone(),
            text_color: self.text_color,
            bk_color: self.bk_color,
            bk_mode: self.bk_mode,
            text_align: self.text_align,
            char_extra: self.char_extra,
            break_extra: self.break_extra,
            break_rem: self.break_rem,
            mapping: self.mapping,
            stretch_mode: self.stretch_mode,
            mapper_flags: self.mapper_flags,
            color_adjustment: self.color_adjustment,
            brush: self.brush,
        };
        self.saved.push(s);
    }

    /// RestoreDC back to `level` (0: none left): the state level `level` + 1 saved comes back,
    /// and the levels after it are gone. A saved bitmap, pen, brush or font that `live` says is
    /// gone (deleted since SaveDC) isn't put back: the current one stays (Wine: dc.c
    /// NtGdiRestoreDC selects the saved handles again, and selecting a deleted one fails).
    pub(crate) fn restore_state(&mut self, level: usize, live: impl Fn(HGDIOBJ) -> bool) {
        if let Some(s) = self.saved.get(level).cloned() {
            if live(s.bitmap.0) {
                self.bitmap = s.bitmap;
            }
            if live(s.pen.0) {
                self.pen = s.pen;
            }
            self.rop2 = s.rop2;
            self.poly_fill_mode = s.poly_fill_mode;
            self.arc_direction = s.arc_direction;
            self.brush_org = s.brush_org;
            self.pos = s.pos;
            if live(s.font) {
                self.font = s.font;
                self.realized = s.realized;
            }
            self.text_color = s.text_color;
            self.bk_color = s.bk_color;
            self.bk_mode = s.bk_mode;
            self.text_align = s.text_align;
            self.char_extra = s.char_extra;
            self.break_extra = s.break_extra;
            self.break_rem = s.break_rem;
            self.mapping = s.mapping;
            self.stretch_mode = s.stretch_mode;
            self.mapper_flags = s.mapper_flags;
            self.color_adjustment = s.color_adjustment;
            if live(s.brush) {
                self.brush = s.brush;
            }
        }
        self.saved.truncate(level);
    }
}

/// Default identity COLORADJUSTMENT (caSize = 24, gammas = 10000, caReferenceWhite = 10000).
pub(crate) fn default_color_adjustment() -> [u8; 24] {
    let words: [u16; 12] = [24, 0, 0, 10000, 10000, 10000, 0, 10000, 0, 0, 0, 0];
    let mut out = [0u8; 24];
    for (to, w) in out
        .iter_mut()
        .zip(words.into_iter().flat_map(u16::to_le_bytes))
    {
        *to = w;
    }
    out
}

impl DC {
    pub fn new(hbitmap: HBITMAP, bitmap: Arc<Bitmap>) -> Self {
        DC {
            bitmap: (hbitmap, bitmap),
            pen: (HPEN::null(), Pen(COLORREF::default())),
            rop2: R2::COPYPEN,
            poly_fill_mode: ALTERNATE,
            arc_direction: AD_COUNTERCLOCKWISE,
            brush_org: POINT::default(),
            pos: POINT::default(),
            font: HGDIOBJ::null(),
            realized: None,
            text_color: 0,
            bk_color: 0xffffff,
            bk_mode: super::text::OPAQUE,
            text_align: 0,
            char_extra: 0,
            break_extra: 0,
            break_rem: 0,
            hwnd: 0,
            own_bitmap: HBITMAP::null(),
            mapping: super::Mapping::default(),
            display: false,
            miter_limit: 10.0,
            stretch_mode: super::BLACKONWHITE,
            mapper_flags: 0,
            color_adjustment: default_color_adjustment(),
            brush: HGDIOBJ::null(),
            bounds: super::bounds::RESET_BOUNDS,
            bounds_enabled: false,
            meta: None,
            saved: Vec::new(),
        }
    }

    pub fn bitmap(&self) -> &Arc<Bitmap> {
        &self.bitmap.1
    }

    pub(crate) fn rop2(&self) -> u32 {
        self.rop2 as u32
    }
}

// Wine: dlls/win32u/dc.c NtGdiCreateCompatibleDC (selects the stock 1x1 monochrome default
// bitmap; a non-NULL hdc must be a live non-WMF DC, else NULL)
#[win32_derive::dllexport(nolock)]
pub fn CreateCompatibleDC(_ctx: &mut Context, hdc: HDC) -> HDC {
    if !hdc.is_null() {
        let valid = gdi32::lock().dcs.get(hdc).is_some()
            && super::metafile::meta_kind(hdc) != Some(super::metafile::MetaKind::Wmf);
        if !valid {
            return HDC::null();
        }
    }
    let mut gdi = gdi32::lock();
    let hbm = gdi.default_bitmap;
    let Some(gdi32::Object::Bitmap(bitmap)) = gdi.objects.get(hbm) else {
        return HDC::null();
    };
    let dc = DC::new(hbm, bitmap.clone());
    gdi.dcs.add(dc)
}

/// Wine: dlls/gdi32/dc.c DeleteDC (get_dc_attr: an unknown DC is FALSE with
/// ERROR_INVALID_HANDLE) and dlls/win32u/dc.c DC_DeleteObject. A window's DC (GetDC) goes too:
/// win32u/dce.c delete_dce frees a cached DCE; a CS_OWNDC/CS_CLASSDC one stays and DeleteDC is
/// TRUE, a released cache DC is FALSE (DC_DeleteObject).
#[win32_derive::dllexport(nolock)]
pub fn DeleteDC(ctx: &mut Context, hdc: HDC) -> bool {
    // A window's own or class DC isn't deleted (TRUE), a released cache DC is no DC (FALSE),
    // a cache one in use leaves user32's list (Wine: dlls/win32u/dc.c DC_DeleteObject).
    if let Some(ret) = crate::user32::dce::delete_dce(hdc) {
        return ret;
    }
    // A disk metafile DC's file is closed (Wine: METADC_DeleteDC -> metadc_free).
    super::metafile_disk::forget(ctx, hdc);
    let mut gdi = gdi32::lock();
    let Some(dc) = gdi.dcs.remove(hdc) else {
        drop(gdi);
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    // A memory DC's own 1x1 bitmap (Wine's is the stock DEFAULT_BITMAP, never freed) goes with
    // it, as release_dc's does, unless another DC has it selected (issue 1002: each
    // CreateCompatibleDC/DeleteDC pair left one).
    super::forget_dc_palette(hdc); // (issue 1003)
    super::forget_dc_levels(hdc);
    let own = dc.own_bitmap;
    if !own.is_null() && !gdi.dcs.iter().any(|(_, d)| d.bitmap.0 == own) {
        gdi.objects.remove(own);
    }
    drop(gdi);
    // Wine: dc.c free_dc_ptr's GDI_dec_ref_count of its objects: deletions DeleteObject
    // deferred while this DC had them selected happen now.
    super::reap_deferred_deletes(ctx);
    true
}

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// Wine: dlls/win32u/dc.c NtGdiGetMiterLimit (a null `limit` is fine).
#[win32_derive::dllexport(nolock)]
pub fn GetMiterLimit(ctx: &mut Context, hdc: HDC, plimit: u32) -> bool {
    let Some(limit) = gdi32::lock().dcs.get(hdc).map(|dc| dc.miter_limit) else {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    if plimit != 0 {
        ctx.memory.write::<f32>(plimit, limit);
    }
    true
}

/// Wine: dlls/gdi32/dc.c SetMiterLimit (below 1.0: FALSE, the limit kept) and
/// dlls/win32u/dc.c NtGdiSetMiterLimit (the old limit out when asked).
#[win32_derive::dllexport(nolock)]
pub fn SetMiterLimit(ctx: &mut Context, hdc: HDC, limit: f32, pold: u32) -> bool {
    let mut gdi = gdi32::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        drop(gdi);
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    if limit < 1.0 {
        return false;
    }
    let old = std::mem::replace(&mut dc.miter_limit, limit);
    drop(gdi);
    if pold != 0 {
        ctx.memory.write::<f32>(pold, old);
    }
    true
}

// Wine: dlls/gdi32/dc.c GetLayout: the DC_ATTR's layout; GDI_ERROR for an unknown DC or a
// metafile DC (no DC_ATTR: get_dc_attr, ERROR_INVALID_HANDLE).
#[win32_derive::dllexport(nolock)]
pub fn GetLayout(_ctx: &mut Context, hdc: HDC) -> u32 {
    let gdi = gdi32::lock();
    match gdi.dcs.get(hdc) {
        Some(dc)
            if !matches!(
                dc.meta.as_deref(),
                Some(super::metafile::Recorder::Wmf { .. })
            ) =>
        {
            dc.mapping.layout
        }
        _ => {
            drop(gdi);
            crate::kernel32::set_last_error(6);
            GDI_ERROR
        }
    }
}

const GDI_ERROR: u32 = 0xffff_ffff;

#[derive(Debug, Clone, Copy, win32_derive::ABIEnum)]
pub enum R2 {
    BLACK = 1,
    NOTMERGEPEN = 2,
    MASKNOTPEN = 3,
    NOTCOPYPEN = 4,
    MASKPENNOT = 5,
    NOT = 6,
    XORPEN = 7,
    NOTMASKPEN = 8,
    MASKPEN = 9,
    NOTXORPEN = 10,
    NOP = 11,
    MERGENOTPEN = 12,
    COPYPEN = 13,
    MERGEPENNOT = 14,
    MERGEPEN = 15,
    WHITE = 16,
}

/// Wine: dlls/gdi32/dc.c SetROP2: a mode outside R2_BLACK..R2_WHITE is 0 with
/// ERROR_INVALID_PARAMETER; an unknown DC is 0 (get_dc_attr: ERROR_INVALID_HANDLE).
#[win32_derive::dllexport(nolock)]
pub fn SetROP2(_ctx: &mut Context, hdc: HDC, rop2: Result<R2, u32>) -> i32 {
    let Ok(rop2) = rop2 else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let mut state = gdi32::lock();
    let Some(dc) = state.dcs.get_mut(hdc) else {
        drop(state);
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    std::mem::replace(&mut dc.rop2, rop2) as i32
}

/// Wine: dlls/gdi32/dc.c get_dc_attr: an unknown DC sets ERROR_INVALID_HANDLE.
fn with_dc<T>(hdc: HDC, none: T, f: impl FnOnce(&mut DC) -> T) -> T {
    let mut state = gdi32::lock();
    match state.dcs.get_mut(hdc) {
        Some(dc) => f(dc),
        None => {
            drop(state);
            crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
            none
        }
    }
}

/// Wine: dlls/gdi32/dc.c GetROP2 (an unknown DC is 0).
#[win32_derive::dllexport(nolock)]
pub fn GetROP2(_ctx: &mut Context, hdc: HDC) -> i32 {
    with_dc(hdc, 0, |dc| dc.rop2 as i32)
}

pub const ALTERNATE: i32 = 1;
pub const WINDING: i32 = 2;

/// Wine: dlls/gdi32/dc.c GetPolyFillMode (an unknown DC is 0).
#[win32_derive::dllexport(nolock)]
pub fn GetPolyFillMode(_ctx: &mut Context, hdc: HDC) -> i32 {
    with_dc(hdc, 0, |dc| dc.poly_fill_mode)
}

/// Wine: dlls/gdi32/dc.c SetPolyFillMode: a mode outside 1..=POLYFILL_LAST (2) is 0 with
/// ERROR_INVALID_PARAMETER; else the previous mode.
#[win32_derive::dllexport(nolock)]
pub fn SetPolyFillMode(_ctx: &mut Context, hdc: HDC, mode: i32) -> i32 {
    if !(ALTERNATE..=WINDING).contains(&mode) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    with_dc(hdc, 0, |dc| std::mem::replace(&mut dc.poly_fill_mode, mode))
}

pub const AD_COUNTERCLOCKWISE: i32 = 1;
pub const AD_CLOCKWISE: i32 = 2;

// provenance: wine-informed dlls/gdi32/dc.c GetArcDirection
/// Wine: dlls/gdi32/dc.c GetArcDirection: the DC's direction; 0 for an unknown DC or a WMF one
/// (get_dc_attr: ERROR_INVALID_HANDLE, it has no DC attributes).
#[win32_derive::dllexport(nolock)]
pub fn GetArcDirection(_ctx: &mut Context, hdc: HDC) -> i32 {
    arc_direction(hdc, None)
}

// provenance: wine-informed dlls/gdi32/dc.c SetArcDirection, dlls/gdi32/emfdc.c EMFDC_SetArcDirection
/// Wine: dlls/gdi32/dc.c SetArcDirection: a direction other than AD_COUNTERCLOCKWISE or
/// AD_CLOCKWISE is 0 with ERROR_INVALID_PARAMETER; an unknown or WMF DC 0 (as GetArcDirection);
/// an EMF DC records EMR_SETARCDIRECTION first; the previous direction.
#[win32_derive::dllexport(nolock)]
pub fn SetArcDirection(_ctx: &mut Context, hdc: HDC, dir: i32) -> i32 {
    if dir != AD_COUNTERCLOCKWISE && dir != AD_CLOCKWISE {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    arc_direction(hdc, Some(dir))
}

fn arc_direction(hdc: HDC, set: Option<i32>) -> i32 {
    use super::metafile as mf;
    let mut gdi = gdi32::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    if matches!(dc.meta.as_deref(), Some(mf::Recorder::Wmf { .. })) {
        drop(gdi);
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    if let (Some(rec), Some(dir)) = (dc.meta.as_deref_mut(), set) {
        rec.emf_record(mf::EMR_SETARCDIRECTION, &[dir as u32]);
    }
    match set {
        Some(dir) => std::mem::replace(&mut dc.arc_direction, dir),
        None => dc.arc_direction,
    }
}

/// Wine: dlls/gdi32/dc.c GetBrushOrgEx (an unknown DC is FALSE). A null or unwritable
/// pointer is FALSE here, where Wine would fault.
#[win32_derive::dllexport(nolock)]
pub fn GetBrushOrgEx(ctx: &mut Context, hdc: HDC, lppt: Ptr<POINT>) -> bool {
    let Some(org) = with_dc(hdc, None, |dc| Some(dc.brush_org)) else {
        return false;
    };
    lppt.addr != 0 && lppt.write(&mut ctx.memory, org).is_some()
}

/// Wine: dlls/gdi32/dc.c SetBrushOrgEx: the old origin to *oldorg when given, an unknown DC
/// is FALSE.
#[win32_derive::dllexport(nolock)]
pub fn SetBrushOrgEx(ctx: &mut Context, hdc: HDC, x: i32, y: i32, oldorg: Ptr<POINT>) -> bool {
    let Some(old) = with_dc(hdc, None, |dc| {
        Some(std::mem::replace(&mut dc.brush_org, POINT { x, y }))
    }) else {
        return false;
    };
    if oldorg.addr != 0 {
        let _ = oldorg.write(&mut ctx.memory, old);
    }
    true
}

/// Wine: dlls/gdi32/dc.c GetCurrentPositionEx (an unknown DC is FALSE). A null or unwritable
/// pointer is FALSE here, where Wine would fault.
#[win32_derive::dllexport(nolock)]
pub fn GetCurrentPositionEx(ctx: &mut Context, hdc: HDC, lppt: Ptr<POINT>) -> bool {
    let Some(pos) = with_dc(hdc, None, |dc| Some(dc.pos)) else {
        return false;
    };
    lppt.addr != 0 && lppt.write(&mut ctx.memory, pos).is_some()
}

/// One pixel (R, G, B, A bytes) of a line in ROP2 mode `rop2`. The mode's number less one is
/// its truth table over pen bit P and destination bit D (bit 2P+D): Wine's table of the 16
/// ROP2s (dlls/win32u/dibdrv/objects.c, the comment above rop2_and_array, and
/// calc_and_xor_masks), applied to all four bytes, as to a 32-bit DIB's whole pixel value.
// provenance: wine-data dlls/win32u/dibdrv/objects.c rop2_and_array, rop2_xor_array (the ROP2 truth table) (LGPL-2.1-or-later)
fn rop2_pixel_32(rop2: R2, pen: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let t = (rop2 as u32).wrapping_sub(1) & 0xf;
    let bit = |p: u8, d: u8| -> u8 {
        let mut v = 0u8;
        if t & 1 != 0 {
            v |= !p & !d;
        }
        if t & 2 != 0 {
            v |= !p & d;
        }
        if t & 4 != 0 {
            v |= p & !d;
        }
        if t & 8 != 0 {
            v |= p & d;
        }
        v
    };
    let [pr, pg, pb, pa] = pen;
    let [dr, dg, db, da] = dst;
    [bit(pr, dr), bit(pg, dg), bit(pb, db), bit(pa, da)]
}

/// rop2_pixel_32 with the alpha byte kept opaque (a host surface's pixels, R, G, B, A).
fn rop2_pixel(rop2: R2, pen: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let [r, g, b, _] = rop2_pixel_32(rop2, pen, dst);
    [r, g, b, 0xff]
}

/// The first `i` in `a..b` where `pred` holds, `b` if none: `pred` is false, then true, over the
/// range (a binary search). (The values here are far inside i128: its arithmetic saturates
/// only so that no step can panic.)
fn first_true(mut a: i128, mut b: i128, pred: impl Fn(i128) -> bool) -> i128 {
    while a < b {
        let m = a.saturating_add(b.saturating_sub(a) >> 1);
        if pred(m) {
            b = m
        } else {
            a = m.saturating_add(1)
        }
    }
    a
}

/// Calls `plot` for each point of the line from `from` to `to` that lies in the `w` x `h`
/// bitmap, `to` itself left out (Windows and Wine draw lines without their last pixel):
/// Bresenham, as Wine's dibdrv (dlls/win32u/dibdrv/objects.c solid_pen_line,
/// bres_line_with_bias). Like Wine, which clips the line to the clip region before stepping
/// along it (objects.c clip_line), only the visible run is walked: the work is bounded by the
/// bitmap, not by the program's coordinates (a LineTo to (0x7fffffff, 1) steps at most `w`
/// points). A line through the exact midpoint of two pixels takes the left or upper one,
/// whichever way it runs ("Cosmetic Lines", learn.microsoft.com, windows-hardware/drivers/
/// display: the grid intersect quantization rule; dib.c "more diagonal solid lines").
// provenance: wine-informed dlls/win32u/dibdrv/objects.c solid_pen_line, bres_line_with_bias, clip_line
fn for_each_line_point(from: POINT, to: POINT, w: i64, h: i64, mut plot: impl FnMut(i64, i64)) {
    for_each_line_point_stepped(from, to, w, h, |x, y, _| plot(x, y));
}

pub(super) fn for_each_line_point_stepped(
    from: POINT,
    to: POINT,
    w: i64,
    h: i64,
    mut plot: impl FnMut(i64, i64, i128),
) {
    let (x0, y0) = (from.x as i128, from.y as i128);
    let (dx, dy) = (
        (to.x as i128).saturating_sub(x0),
        (to.y as i128).saturating_sub(y0),
    );
    let (ax, ay) = (dx.saturating_abs(), dy.saturating_abs());
    // Step i (0 <= i < major) along the major axis; the minor axis has moved k(i) =
    // ceil((i * minor - major / 2) / major) steps by then (0 while that is negative): the
    // error term starting at major / 2, less minor each step, plus major at each minor step.
    let (major, minor, m0, n0, sm, sn, mlim, nlim) = if ax >= ay {
        (
            ax,
            ay,
            x0,
            y0,
            dx.signum(),
            dy.signum(),
            w as i128,
            h as i128,
        )
    } else {
        (
            ay,
            ax,
            y0,
            x0,
            dy.signum(),
            dx.signum(),
            h as i128,
            w as i128,
        )
    };
    if major == 0 {
        return;
    }
    // (At a midpoint the minor step waits when it goes right or down, and is taken when it goes
    // left or up.)
    let half = (major >> 1).saturating_sub(i128::from(major & 1 == 0 && sn < 0));
    let k = |i: i128| -> i128 {
        let e = i.saturating_mul(minor).saturating_sub(half);
        if e <= 0 {
            0
        } else {
            // (major > 0 here.)
            e.saturating_add(major.saturating_sub(1))
                .checked_div(major)
                .unwrap_or(0)
        }
    };
    // The steps whose major coordinate m0 + sm * i is in 0..mlim.
    let (mut lo, mut hi) = if sm > 0 {
        (m0.saturating_neg(), mlim.saturating_sub(m0))
    } else {
        (
            m0.saturating_sub(mlim).saturating_add(1),
            m0.saturating_add(1),
        )
    };
    lo = lo.max(0);
    hi = hi.min(major);
    if lo >= hi {
        return;
    }
    // ... and whose minor coordinate n0 + sn * k(i) is in 0..nlim: k never decreases, so these
    // are one run of steps.
    let n = |i: i128| n0.saturating_add(sn.saturating_mul(k(i)));
    match sn {
        0 if !(0..nlim).contains(&n0) => return,
        0 => {}
        1 => {
            let (l, h) = (
                first_true(lo, hi, |i| n(i) >= 0),
                first_true(lo, hi, |i| n(i) >= nlim),
            );
            (lo, hi) = (l, h);
        }
        _ => {
            let (l, h) = (
                first_true(lo, hi, |i| n(i) < nlim),
                first_true(lo, hi, |i| n(i) < 0),
            );
            (lo, hi) = (l, h);
        }
    }
    for i in lo..hi {
        let (m, n) = (m0.saturating_add(sm.saturating_mul(i)), n(i));
        let (x, y) = if ax >= ay { (m, n) } else { (n, m) };
        plot(x as i64, y as i64, i);
    }
}

/// LineTo's drawing into a bitmap other than a 32-bit top-down one: each point of the line
/// (the end point not drawn) inside the bitmap and the DC's clip region set to the pen's pixel
/// under the ROP2. Nothing for a bitmap without pixels (issue 1857) or a pen colour the bitmap
/// can't hold (8 bits or fewer without a colour table).
// provenance: wine-informed dlls/win32u/dibdrv/objects.c solid_pen_line, dashed_pen_lines, get_pixel_color
#[allow(clippy::too_many_arguments)]
fn line_any_depth(
    ctx: &mut Context,
    hdc: HDC,
    bitmap: &super::Bitmap,
    (from, to): (POINT, POINT),
    color: u32,
    bk: u32,
    rop2: u32,
    alternate: bool,
) {
    if bitmap.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "LineTo into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return;
    }
    let Some(pixel) = super::fill::pixel_color(hdc, bitmap, color, bk, true) else {
        crate::faked::faked!(
            "gdi32",
            "LineTo into a bitmap of 8 bits or fewer without a colour table: nothing drawn"
        );
        return;
    };
    let (and, xor) = super::fill::rop2_masks(rop2, pixel);
    let clip = super::draw_clip::DrawClip::of(hdc);
    let (w, h) = (i64::from(bitmap.width), i64::from(bitmap.height));
    for_each_line_point_stepped(from, to, w, h, |px, py, step| {
        if alternate && (step & 1) != 0 {
            return;
        }
        let (Ok(px), Ok(py)) = (i32::try_from(px), i32::try_from(py)) else {
            return;
        };
        if clip.contains(px, py) {
            let r = (px, py, px.saturating_add(1), py.saturating_add(1));
            super::fill::solid_rect(&mut ctx.memory, bitmap, r, and, xor);
        }
    });
}

// provenance: wine-informed dlls/gdi32/painting.c LineTo, dlls/win32u/dibdrv/objects.c solid_pen_line, dashed_pen_lines
#[win32_derive::dllexport(nolock)]
pub fn LineTo(ctx: &mut Context, hdc: HDC, x: i32, y: i32) -> bool {
    // A PS_NULL pen draws nothing (Wine: dlls/win32u/dibdrv/objects.c null_pen_lines); the
    // bounds and the position still move. (Before the lock: logpen_of takes it.)
    let pen = gdi32::lock().dcs.get(hdc).map(|dc| dc.pen.0);
    let pen_log = pen.and_then(super::pen::logpen_of);
    let pen_style = pen_log.as_ref().map_or(super::pen::PS_SOLID, |l| {
        l.style & super::pen::PS_STYLE_MASK
    });
    let null_pen = pen_style == super::pen::PS_NULL;
    let alternate = pen_style == super::pen::PS_ALTERNATE;
    let mut state = gdi32::lock();
    // Wine: dlls/gdi32/painting.c LineTo (an unknown DC: FALSE).
    let Some(dc) = state.dcs.get_mut(hdc) else {
        return false;
    };
    // Wine: dibdrv_LineTo adds the line's extent to the bounds (add_pen_lines_bounds) whatever
    // the bitmap and pen, a NULL pen too.
    let inflate = super::bounds::pen_bounds_inflate(dc, pen_log.as_ref());
    let ends = [
        dc.mapping.lp_to_dp(dc.pos),
        dc.mapping.lp_to_dp(POINT { x, y }),
    ];
    let line = super::bounds::line_bounds(&ends, inflate);
    let bounds_on = dc.bounds_enabled;
    if bounds_on {
        drop(state);
        super::bounds::add_clipped_bounds(hdc, line);
        state = gdi32::lock();
    }
    let Some(dc) = state.dcs.get_mut(hdc) else {
        return false;
    };
    if null_pen {
        dc.pos = POINT { x, y };
        return true;
    }
    let bitmap = dc.bitmap().clone();
    if bitmap.pixels == 0 {
        // A screen DC's bitmap: no pixels behind it. Never write through guest address 0.
        crate::faked::faked!(
            "gdi32",
            "LineTo into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        dc.pos = POINT { x, y };
        return true;
    }
    if pen_log
        .as_ref()
        .is_some_and(|log| !super::stroke::is_plain(log, &dc.mapping))
    {
        // A wide, dashed, hatched or patterned pen.
        dc.pos = POINT { x, y };
        drop(state);
        let figure = super::stroke::figure(&ends, false);
        super::stroke::stroke_figures(&mut ctx.memory, hdc, &[figure]);
        return true;
    }
    if !bitmap.is_simple() {
        // Other depths (and bottom-up 32 bits): the pen's pixel as Wine's dibdrv pens take it
        // (dlls/win32u/dibdrv/objects.c get_pixel_color(..., TRUE): at 1 bpp, a colour that
        // isn't exactly black or white is the entry the background colour isn't), mixed by the
        // ROP2's masks (solid_pen_line, calc_and_xor_masks) one pixel at a time.
        let (color, bk, rop2) = (dc.pen.1.0.0, dc.bk_color, dc.rop2);
        dc.pos = POINT { x, y };
        let pin = state.pin_pixels(&[bitmap.pixels]);
        drop(state);
        line_any_depth(
            ctx,
            hdc,
            &bitmap,
            ends.into(),
            color,
            bk,
            rop2 as u32,
            alternate,
        );
        pin.release(ctx);
        return true;
    }

    // Every ROP2 mix, as Wine's dibdrv applies it (rop2_pixel); R2_NOP leaves the pixels.
    let (pen, rop2) = (dc.pen.1.0.to_pixel(), dc.rop2);
    // A DIB section's pixels are B, G, R, X, the pen's X byte 0 (Wine: dibdrv rgb_to_pixel), and
    // the mix applies to all 32 bits (issue 1001: the pen went in as R, G, B, A, red and blue
    // swapped).
    let bgrx = bitmap.bgrx;
    let pen = if bgrx {
        let [r, g, b, _] = pen;
        [b, g, r, 0]
    } else {
        pen
    };
    let [from, to] = ends;
    dc.pos = POINT { x, y };
    // (Like Windows, the end point itself isn't drawn; points outside the bitmap are clipped.)
    let (w, h, stride) = (
        bitmap.width as i64,
        bitmap.height as i64,
        bitmap.stride() as i64,
    );
    let pin = state.pin_pixels(&[bitmap.pixels]);
    drop(state);
    // Wine: dibdrv_LineTo draws only the parts of the line in the DC's region (solid_pen_line's
    // get_clipped_rects); the position moves either way.
    let clip = super::draw_clip::DrawClip::of(hdc);
    let pixels = bitmap.pixels_mut(&mut ctx.memory);
    for_each_line_point_stepped(from, to, w, h, |px, py, step| {
        if alternate && (step & 1) != 0 {
            return;
        }
        if !clip.contains(
            i32::try_from(px).unwrap_or(i32::MAX),
            i32::try_from(py).unwrap_or(i32::MAX),
        ) {
            return;
        }
        let i = py
            .saturating_mul(stride)
            .saturating_add(px.saturating_mul(4));
        if let Some(dst) = usize::try_from(i)
            .ok()
            .and_then(|i| pixels.get_mut(i..))
            .and_then(|p| p.get_mut(..4))
            .and_then(|d| <&mut [u8; 4]>::try_from(d).ok())
        {
            *dst = if bgrx {
                rop2_pixel_32(rop2, pen, *dst)
            } else {
                rop2_pixel(rop2, pen, *dst)
            };
        }
    });
    pin.release(ctx);
    true
}

// Wine: dlls/gdi32/dc.c MoveToEx (win32u NtGdiMoveTo): the previous position goes to *pt; an
// unknown DC is FALSE.
#[win32_derive::dllexport(nolock)]
pub fn MoveToEx(ctx: &mut Context, hdc: HDC, x: i32, y: i32, lppt: Ptr<POINT>) -> bool {
    let mut state = gdi32::lock();
    let Some(dc) = state.dcs.get_mut(hdc) else {
        return false;
    };
    let prev = std::mem::replace(&mut dc.pos, POINT { x, y });
    if lppt.addr != 0 {
        let _ = lppt.write(&mut ctx.memory, prev);
    }
    true
}

// Wine: dlls/gdi32/dc.c SetLayout: a WMF DC records META_SETLAYOUT (metadc.c
// METADC_SetLayout: the low word, then the high one) and answers TRUE; an EMF DC records
// EMR_SETLAYOUT and goes on; then win32u/dc.c NtGdiSetLayout (the previous layout, GDI_ERROR for
// an unknown DC; Mapping::set_layout).
#[win32_derive::dllexport(nolock)]
pub fn SetLayout(_ctx: &mut Context, hdc: HDC, l: u32 /* DC_LAYOUT */) -> u32 {
    const META_SETLAYOUT: u16 = 0x0149;
    const EMR_SETLAYOUT: u32 = 115;
    if let Some(r) = super::metafile::record_setter(
        hdc,
        (META_SETLAYOUT, &[l as u16, (l >> 16) as u16]),
        (EMR_SETLAYOUT, &[l]),
    ) {
        return r;
    }
    let width = super::clip::mirror_width(hdc);
    let mut gdi = gdi32::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        drop(gdi);
        crate::kernel32::set_last_error(6);
        return GDI_ERROR;
    };
    if l & super::LAYOUT_RTL != 0 {
        crate::faked::faked!(
            "gdi32",
            "SetLayout(LAYOUT_RTL): drawing that ignores the mapping (BitBlt, PatBlt, fills) isn't mirrored"
        );
    }
    dc.mapping.set_layout(l, width)
}

// provenance: wine-informed dlls/gdi32/dc.c SetPixelV
/// Wine: dlls/gdi32/dc.c SetPixelV: SetPixel, TRUE unless it answered CLR_INVALID.
#[win32_derive::dllexport(nolock)]
pub fn SetPixelV(ctx: &mut Context, hdc: HDC, x: i32, y: i32, color: COLORREF) -> bool {
    SetPixel(ctx, hdc, x, y, color).0 != 0xffff_ffff
}

// provenance: wine-informed dlls/win32u/painting.c NtGdiSetPixel, dlls/win32u/dibdrv/graphics.c dibdrv_SetPixel
/// Wine: dlls/win32u/painting.c NtGdiSetPixel (an unknown DC is CLR_INVALID) and
/// dlls/win32u/dibdrv/graphics.c dibdrv_SetPixel, at every DIB depth: the point goes through the
/// DC's mapping (lp_to_dp); its 1x1 rectangle joins the bounds (add_clipped_bounds); the colour
/// becomes the bitmap's pixel without the 1-bpp background massaging (get_pixel_color(...,
/// FALSE): PALETTEINDEX through the DC's palette, DIBINDEX the index itself); that pixel is
/// filled with the DC's ROP2 where the clip region allows (fill_with_pixel); and the colour the
/// pixel stands for (pixel_to_colorref) is returned whether or not anything was drawn. Issue
/// 1015: it drew nothing, logged only as a warning; it drew only into 32-bit top-down bitmaps.
#[win32_derive::dllexport(nolock)]
pub fn SetPixel(ctx: &mut Context, hdc: HDC, x: i32, y: i32, color: COLORREF) -> COLORREF {
    // Wine: dlls/gdi32/dc.c SetPixel: a WMF DC records META_SETPIXEL (metadc.c METADC_SetPixel:
    // parameters color low, color high, y, x) and answers TRUE (1); an EMF DC records
    // EMR_SETPIXELV (emfdc.c EMFDC_SetPixel), then its driver (dlls/win32u/emfdrv.c
    // EMFDRV_SetPixel) adds the point to the bounds, draws nothing and answers CLR_INVALID.
    let [lo, hi] = super::metafile::color_words(color.0);
    if let Some(r) = super::metafile::record_setter(
        hdc,
        (
            super::metafile::META_SETPIXEL,
            &[lo, hi, y as u16, x as u16],
        ),
        (
            super::metafile::EMR_SETPIXELV,
            &[x as u32, y as u32, color.0],
        ),
    ) {
        return COLORREF(r);
    }
    if matches!(
        super::metafile::meta_kind(hdc),
        Some(super::metafile::MetaKind::Emf)
    ) {
        super::metafile::emf_update_bounds(hdc, [x, y, x, y]);
        return COLORREF(0xffff_ffff); // CLR_INVALID
    }
    let mut state = gdi32::lock();
    let Some(dc) = state.dcs.get(hdc) else {
        return COLORREF(0xffff_ffff); // CLR_INVALID
    };
    // A window DC got before the host window (user32 new_window_dc) has the placeholder bitmap
    // without pixels but stands for the window's part of the 32-bit screen, as a display DC.
    let display = dc.display || (dc.hwnd != 0 && dc.bitmap().pixels == 0);
    let (bitmap, rop2, bk) = (dc.bitmap().clone(), dc.rop2, dc.bk_color);
    let p = dc.mapping.lp_to_dp(POINT { x, y });
    let pin = state.pin_pixels(&[bitmap.pixels]);
    drop(state);
    let rect = crate::RECT {
        left: p.x,
        top: p.y,
        right: p.x.saturating_add(1),
        bottom: p.y.saturating_add(1),
    };
    super::bounds::add_clipped_bounds(hdc, rect);
    // A display DC (GetDC(NULL), GetDC before the host window) stands for the 32-bit screen:
    // nothing is drawn into its placeholder bitmap, and its answer is the colour as a 32-bit
    // DIB gives it (PALETTEINDEX through the DC's palette, DIBINDEX pixel 0, black).
    if display {
        crate::faked::faked!(
            "gdi32",
            "SetPixel on a display DC: nothing drawn (no screen surface), the colour answered"
        );
        return COLORREF(if color.0 >> 16 == 0x10ff {
            0
        } else if color.0 & (1 << 24) != 0 {
            gdi32::dc_palette_rgb(hdc, color.0 as u16)
        } else {
            color.0 & 0x00ff_ffff
        });
    }
    if bitmap.pixels == 0 {
        // A memory DC (no window)'s 1x1 default bitmap has no pixels behind it here: nothing to draw
        // into, but the answer is still the colour its pixel gets (Wine: dibdrv_SetPixel
        // answers get_pixel_color then pixel_to_colorref first): black or white, the nearer.
        crate::faked::faked!(
            "gdi32",
            "SetPixel into a bitmap without pixels (a new memory DC's 1x1 default): nothing drawn"
        );
        return super::fill::pixel_color(hdc, &bitmap, color.0, bk, false).map_or_else(
            || {
                let [r, g, b] = color.to_rgb();
                COLORREF::from_rgb(r, g, b)
            },
            |pixel| super::fill::pixel_to_colorref(&bitmap, pixel),
        );
    }
    let Some(pixel) = super::fill::pixel_color(hdc, &bitmap, color.0, bk, false) else {
        crate::faked::faked!(
            "gdi32",
            "SetPixel into a bitmap of 8 bits or fewer without a colour table: nothing drawn"
        );
        let [r, g, b] = color.to_rgb();
        return COLORREF::from_rgb(r, g, b);
    };
    let set = super::fill::pixel_to_colorref(&bitmap, pixel);
    let (and, xor) = super::fill::rop2_masks(rop2 as u32, pixel);
    // One pixel: inside the clip or not (Wine: get_clipped_rects of its 1x1 rectangle).
    if super::draw_clip::DrawClip::of(hdc).contains(p.x, p.y) {
        let r = (rect.left, rect.top, rect.right, rect.bottom);
        super::fill::solid_rect(&mut ctx.memory, &bitmap, r, and, xor);
    }
    pin.release(ctx);
    set
}

#[cfg(test)]
mod line_tests {
    use super::*;

    /// The ROP2 modes as Wine's table of them (dlls/win32u/dibdrv/objects.c, above
    /// rop2_and_array): COPYPEN is P, XORPEN P ^ D, NOT ~D, BLACK 0, WHITE 1, NOP D,
    /// MASKPEN P & D, MERGEPEN P | D, NOTCOPYPEN ~P.
    // provenance: wine-data dlls/win32u/dibdrv/objects.c (the ROP2 table's comment) (LGPL-2.1-or-later)
    #[test]
    fn rop2_modes() {
        let (p, d) = ([0xf0, 0x0f, 0xff, 0xff], [0xcc, 0xcc, 0x00, 0x12]);
        assert_eq!(rop2_pixel(R2::COPYPEN, p, d), [0xf0, 0x0f, 0xff, 0xff]);
        assert_eq!(rop2_pixel(R2::XORPEN, p, d), [0x3c, 0xc3, 0xff, 0xff]);
        assert_eq!(rop2_pixel(R2::NOT, p, d), [0x33, 0x33, 0xff, 0xff]);
        assert_eq!(rop2_pixel(R2::BLACK, p, d), [0, 0, 0, 0xff]);
        assert_eq!(rop2_pixel(R2::WHITE, p, d), [0xff, 0xff, 0xff, 0xff]);
        assert_eq!(rop2_pixel(R2::NOP, p, d), [0xcc, 0xcc, 0x00, 0xff]);
        assert_eq!(rop2_pixel(R2::MASKPEN, p, d), [0xc0, 0x0c, 0x00, 0xff]);
        assert_eq!(rop2_pixel(R2::MERGEPEN, p, d), [0xfc, 0xcf, 0xff, 0xff]);
        assert_eq!(rop2_pixel(R2::NOTCOPYPEN, p, d), [0x0f, 0xf0, 0x00, 0xff]);
    }

    fn points(from: (i32, i32), to: (i32, i32), w: i64, h: i64) -> Vec<(i64, i64)> {
        let mut v = Vec::new();
        let (from, to) = (
            POINT {
                x: from.0,
                y: from.1,
            },
            POINT { x: to.0, y: to.1 },
        );
        for_each_line_point(from, to, w, h, |x, y| v.push((x, y)));
        v
    }

    /// Every step, without its end point (Wine's dibdrv draws lines without their last pixel),
    /// in each direction; along an axis too.
    #[test]
    fn line_steps() {
        assert_eq!(points((0, 0), (3, 3), 10, 10), vec![(0, 0), (1, 1), (2, 2)]);
        assert_eq!(points((3, 3), (0, 0), 10, 10), vec![(3, 3), (2, 2), (1, 1)]);
        assert_eq!(points((1, 2), (1, 5), 10, 10), vec![(1, 2), (1, 3), (1, 4)]);
        assert_eq!(points((4, 2), (1, 2), 10, 10), vec![(4, 2), (3, 2), (2, 2)]);
        let p = points((0, 4), (4, 2), 10, 10);
        assert_eq!(p.len(), 4);
        assert_eq!(p.first(), Some(&(0, 4)));
        assert!(
            p.windows(2)
                .all(|s| s[1].0 == s[0].0 + 1 && (2..=4).contains(&s[1].1))
        );
        assert!(points((2, 2), (2, 2), 10, 10).is_empty());
    }

    /// Clipping: only the points inside the bitmap, the same as stepping the whole line and
    /// dropping the others.
    #[test]
    fn line_clipped_as_unclipped() {
        for (from, to) in [
            ((-5, -3), (12, 9)),
            ((12, 1), (-7, 6)),
            ((3, -9), (5, 14)),
            ((9, 9), (-9, -2)),
        ] {
            let all = points(from, to, i64::MAX, i64::MAX);
            let unclipped: Vec<_> = points(from, to, 1 << 40, 1 << 40);
            assert_eq!(all, unclipped);
            // (Points with negative coordinates aren't in any bitmap: shift into view to check.)
            let shift = |(x, y): (i32, i32)| (x + 20, y + 20);
            let full = points(shift(from), shift(to), 100, 100);
            let want: Vec<_> = full
                .iter()
                .copied()
                .filter(|&(x, y)| (20..28).contains(&x) && (20..26).contains(&y))
                .map(|(x, y)| (x - 20, y - 20))
                .collect();
            assert_eq!(points(from, to, 8, 6), want, "{from:?} -> {to:?}");
        }
    }

    /// A line to coordinates far outside the bitmap (a program's garbage): the work and the
    /// points are bounded by the bitmap, not the coordinates (a list of the line's 2^31 points
    /// was 16 GB).
    #[test]
    fn line_to_far_coordinates() {
        let p = points((0, 0), (i32::MAX, 1), 4, 4);
        assert_eq!(p, vec![(0, 0), (1, 0), (2, 0), (3, 0)]);
        let p = points((i32::MIN, i32::MIN), (i32::MAX, i32::MAX), 3, 3);
        assert_eq!(p, vec![(0, 0), (1, 1), (2, 2)]);
        let p = points((2, i32::MAX), (2, i32::MIN), 4, 4);
        assert_eq!(p, vec![(2, 3), (2, 2), (2, 1), (2, 0)]);
    }
}
