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
        let dc = DC::new(hbitmap, bitmap);
        self.dcs.add(dc)
    }

    // provenance: wine-informed dlls/win32u/dce.c release_dc
    pub fn release_dc(&mut self, hdc: HDC) {
        let hwnd = self.dcs.get(hdc).map_or(0, |dc| dc.hwnd);
        self.dcs.remove(hdc);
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
    /// The mapping mode and the window/viewport origins and extents (mapping.rs).
    pub mapping: super::Mapping,
    /// A DC of the display (CreateDC("DISPLAY"), GetDC(NULL)): OBJ_DC, not OBJ_MEMDC.
    pub display: bool,
    /// The miter limit (Wine: dlls/win32u/dc.c set_initial_dc_state, 10.0).
    pub miter_limit: f32,
    /// SetStretchBltMode's mode, which StretchBlt shrinks by (Wine: dlls/win32u/dc.c
    /// set_initial_dc_state, BLACKONWHITE).
    pub stretch_mode: i32,
}

impl DC {
    pub fn new(hbitmap: HBITMAP, bitmap: Arc<Bitmap>) -> Self {
        DC {
            bitmap: (hbitmap, bitmap),
            pen: (HPEN::null(), Pen(COLORREF::default())),
            rop2: R2::COPYPEN,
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
            mapping: super::Mapping::default(),
            display: false,
            miter_limit: 10.0,
            stretch_mode: super::BLACKONWHITE,
        }
    }

    pub fn bitmap(&self) -> &Arc<Bitmap> {
        &self.bitmap.1
    }
}

// Wine: dlls/win32u/dc.c NtGdiCreateCompatibleDC (a 1x1 monochrome default bitmap)
#[win32_derive::dllexport]
pub fn CreateCompatibleDC(_ctx: &mut Context, hdc: HDC) -> HDC {
    // 1x1 monochrome bitmap
    let bitmap = Bitmap {
        width: 1,
        height: 1,
        is_bottom_up: false,
        bit_count: 1,
        palette: Box::new([COLORREF::default()]),
        pixels: 0,
        bgrx: false,
        masks: crate::bitmap_format::MASKS_555,
        dib: false,
    };
    let new_hdc = gdi32::lock().new_memory_dc(bitmap);
    if hdc.is_null() {
        // memory DC compatible with screen
        new_hdc
    } else {
        // memory DC compatible with hdc
        new_hdc
    }
}

/// Wine: dlls/gdi32/dc.c DeleteDC (get_dc_attr: an unknown DC is FALSE with
/// ERROR_INVALID_HANDLE) and dlls/win32u/dc.c DC_DeleteObject. A window's DC (GetDC) goes too:
/// win32u/dce.c delete_dce frees a cached DCE (only a CS_OWNDC/CS_CLASSDC one is refused, and
/// ours are all cached).
#[win32_derive::dllexport]
pub fn DeleteDC(_ctx: &mut Context, hdc: HDC) -> bool {
    if gdi32::lock().dcs.remove(hdc).is_none() {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    true
}

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// Wine: dlls/win32u/dc.c NtGdiGetMiterLimit (a null `limit` is fine).
#[win32_derive::dllexport]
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
#[win32_derive::dllexport]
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

#[win32_derive::dllexport]
pub fn GetLayout(_ctx: &mut Context, _hdc: HDC) -> u32 {
    0 // LTR
}

#[derive(Debug, win32_derive::ABIEnum)]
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
#[win32_derive::dllexport]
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

fn ascending(a: i32, b: i32) -> std::ops::RangeInclusive<i32> {
    if a < b { a..=b } else { b..=a }
}

#[win32_derive::dllexport]
pub fn LineTo(ctx: &mut Context, hdc: HDC, x: i32, y: i32) -> bool {
    let mut state = gdi32::lock();
    // Wine: dlls/gdi32/painting.c LineTo (an unknown DC: FALSE).
    let Some(dc) = state.dcs.get_mut(hdc) else {
        return false;
    };
    let bitmap = dc.bitmap().clone();
    if !bitmap.is_simple() {
        // Only 32-bit top-down bitmaps are drawn into; the pen position still moves.
        crate::faked::faked!(
            "gdi32",
            "LineTo into a bitmap that isn't 32-bit top-down: nothing drawn"
        );
        dc.pos = POINT { x, y };
        return true;
    }

    // The mixes drawn: R2_COPYPEN, R2_BLACK, R2_WHITE; R2_NOP draws nothing. Others draw
    // nothing either (faked).
    let color = match dc.rop2 {
        R2::COPYPEN => Some(dc.pen.1.0),
        R2::WHITE => Some(COLORREF::from_rgb(0xff, 0xff, 0xff)),
        R2::BLACK => Some(COLORREF::from_rgb(0, 0, 0)),
        R2::NOP => None,
        _ => {
            crate::faked::faked!(
                "gdi32",
                "LineTo with a ROP2 mix other than COPYPEN, BLACK, WHITE, NOP: nothing drawn"
            );
            None
        }
    };
    let from = dc.pos;
    dc.pos = POINT { x, y };
    let Some(color) = color else {
        return true;
    };
    if x != from.x && y != from.y {
        // Only axis-aligned lines are drawn.
        crate::faked::faked!("gdi32", "LineTo of a diagonal line: nothing drawn");
        return true;
    }
    // (Like Windows, the end point itself isn't drawn; points outside the bitmap are clipped.)
    let (w, h, stride) = (
        bitmap.width as i64,
        bitmap.height as i64,
        bitmap.stride() as i64,
    );
    let pixels = bitmap.pixels_mut(&mut ctx.memory);
    let points: Vec<(i32, i32)> = if x == from.x {
        ascending(from.y, y).map(|py| (x, py)).collect()
    } else {
        ascending(from.x, x).map(|px| (px, y)).collect()
    };
    for (px, py) in points {
        if (px, py) == (x, y) || !(0..w).contains(&(px as i64)) || !(0..h).contains(&(py as i64)) {
            continue;
        }
        let i = (py as i64)
            .saturating_mul(stride)
            .saturating_add((px as i64).saturating_mul(4));
        if let Some(dst) = usize::try_from(i)
            .ok()
            .and_then(|i| pixels.get_mut(i..))
            .and_then(|p| p.get_mut(..4))
        {
            for (d, s) in dst.iter_mut().zip(color.to_pixel()) {
                *d = s;
            }
        }
    }
    true
}

// Wine: dlls/gdi32/dc.c MoveToEx (win32u NtGdiMoveTo): the previous position goes to *pt; an
// unknown DC is FALSE.
#[win32_derive::dllexport]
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

#[win32_derive::dllexport]
pub fn SetLayout(_ctx: &mut Context, _hdc: HDC, _l: u32 /* DC_LAYOUT */) -> u32 {
    0 // the previous layout: left to right
}

#[win32_derive::dllexport]
pub fn SetPixel(_ctx: &mut Context, _hdc: HDC, _x: i32, _y: i32, _color: COLORREF) -> COLORREF {
    log::warn!("SetPixel: not drawn");
    _color
}
