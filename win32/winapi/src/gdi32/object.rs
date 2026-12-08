use std::sync::Arc;

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, Bitmap, COLORREF, HDC, HGDIOBJ, HPEN},
};

#[derive(Debug, Clone)]
pub struct Brush(pub COLORREF);

#[derive(Debug, Clone)]
pub struct Pen(pub COLORREF);

// Wine: dlls/gdi32/objects.c CreatePen (a style outside PS_SOLID..PS_INSIDEFRAME is PS_SOLID),
// dlls/win32u/pen.c NtGdiCreatePen (PS_NULL is the stock NULL_PEN). Any style and width make a
// pen; LineTo draws every pen solid and one pixel wide (faked below).
#[win32_derive::dllexport]
pub fn CreatePen(
    _ctx: &mut Context,
    iStyle: u32, /* PEN_STYLE */
    cWidth: i32,
    color: COLORREF,
) -> HPEN {
    const PS_NULL: u32 = 5;
    const PS_INSIDEFRAME: u32 = 6;
    let style = if iStyle as i32 > PS_INSIDEFRAME as i32 || (iStyle as i32) < 0 {
        0
    } else {
        iStyle
    };
    if style == PS_NULL {
        return GetStockObject(_ctx, Ok(GetStockObjectArg::NULL_PEN));
    }
    if style != 0 || cWidth > 1 {
        crate::faked::faked!(
            kind: "flag",
            "gdi32",
            "CreatePen style other than PS_SOLID, or wider than 1: drawn solid, 1 pixel wide"
        );
    }
    let pen = Pen(color);
    gdi32::lock().objects.add(Object::Pen(pen))
}

pub enum Object {
    Bitmap(Arc<Bitmap>),
    Brush(Brush),
    Pen(Pen),
    /// Text isn't drawn; fonts only need to exist.
    Font,
    /// A logical palette: its PALETTEENTRYs (red, green, blue, flags; little-endian u32s). It
    /// only holds colors: an 8-bit game's screen palette is DirectDraw's.
    Palette(Vec<u32>),
}

impl Object {
    pub fn unwrap_brush(&self) -> Brush {
        let Object::Brush(brush) = self else { panic!() };
        brush.clone()
    }
}

#[repr(C)]
#[derive(zerocopy::Immutable, zerocopy::IntoBytes)]
pub struct BITMAP {
    bmType: u32,
    bmWidth: u32,
    bmHeight: u32,
    bmWidthBytes: u32,
    bmPlanes: u16,
    bmBitsPixel: u16,
    bmBits: u32,
}

#[win32_derive::dllexport]
pub fn GetObjectA(ctx: &mut Context, handle: HGDIOBJ, size: u32, lpOut: Ptr<BITMAP>) -> u32 {
    let state = gdi32::lock();
    // A bitmap's BITMAP (a DIBSECTION's leading BITMAP for a larger buffer); other objects
    // aren't described (0, as for an invalid handle).
    let Some(Object::Bitmap(bitmap)) = state.objects.get(handle) else {
        log::warn!("GetObjectA({handle:?}): not a bitmap");
        return 0;
    };
    let size = std::mem::size_of::<BITMAP>() as u32;
    if lpOut.addr == 0 {
        return size;
    }
    let fields = BITMAP {
        bmType: 0,
        bmWidth: bitmap.width,
        bmHeight: bitmap.height,
        bmWidthBytes: 0,
        bmPlanes: 0,
        bmBitsPixel: bitmap.bit_count as u16,
        bmBits: 0,
    };
    lpOut.write(&mut ctx.memory, fields).unwrap();
    size
}

#[derive(Debug, win32_derive::ABIEnum)]
pub enum GetStockObjectArg {
    WHITE_BRUSH = 0,
    LTGRAY_BRUSH = 1,
    GRAY_BRUSH = 2,
    DKGRAY_BRUSH = 3,
    BLACK_BRUSH = 4,
    NULL_BRUSH = 5,
    WHITE_PEN = 6,
    BLACK_PEN = 7,
    NULL_PEN = 8,
    OEM_FIXED_FONT = 10,
    ANSI_FIXED_FONT = 11,
    ANSI_VAR_FONT = 12,
    SYSTEM_FONT = 13,
    DEVICE_DEFAULT_FONT = 14,
    DEFAULT_PALETTE = 15,
    SYSTEM_FIXED_FONT = 16,
    DEFAULT_GUI_FONT = 17,
    DC_BRUSH = 18,
    DC_PEN = 19,
}

#[win32_derive::dllexport]
pub fn GetStockObject(_ctx: &mut Context, i: Result<GetStockObjectArg, u32>) -> HGDIOBJ {
    use GetStockObjectArg::*;
    // No such stock object: NULL, as Windows answers.
    let Ok(i) = i else {
        log::warn!("GetStockObject({i:?}): no such object");
        return HGDIOBJ::null();
    };
    let object = match i {
        WHITE_BRUSH | NULL_BRUSH | DC_BRUSH => {
            Object::Brush(Brush(COLORREF::from_rgb(0xff, 0xff, 0xff)))
        }
        LTGRAY_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0xc0, 0xc0, 0xc0))),
        GRAY_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0x80, 0x80, 0x80))),
        DKGRAY_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0x40, 0x40, 0x40))),
        BLACK_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0x00, 0x00, 0x00))),
        WHITE_PEN => Object::Pen(Pen(COLORREF::from_rgb(0xff, 0xff, 0xff))),
        BLACK_PEN | NULL_PEN | DC_PEN => Object::Pen(Pen(COLORREF::from_rgb(0, 0, 0))),
        _ => Object::Font, // the fonts, and DEFAULT_PALETTE
    };
    gdi32::lock().objects.add(object)
}

#[win32_derive::dllexport]
pub fn SelectObject(_ctx: &mut Context, hdc: HDC, h: HGDIOBJ) -> HGDIOBJ {
    if h.is_null_or_invalid() {
        log::warn!("SelectObject: ignoring null select, likely from a prior stub");
        return HGDIOBJ::null();
    }
    // Wine: dlls/gdi32/objects.c SelectObject: an unknown DC or object selects nothing (NULL).
    let state = &mut *gdi32::lock();
    let (Some(dc), Some(object)) = (state.dcs.get_mut(hdc), state.objects.get(h)) else {
        return HGDIOBJ::null();
    };
    match object {
        Object::Bitmap(bitmap) => {
            let prev = dc.bitmap.0;
            dc.bitmap = (h, bitmap.clone());
            prev
        }
        Object::Pen(pen) => {
            let prev = dc.pen.0;
            dc.pen = (h, pen.clone());
            prev
        }
        // Brushes and fonts don't affect anything drawn here.
        Object::Brush(_) | Object::Font => HGDIOBJ::null(),
        // SelectPalette selects palettes.
        Object::Palette(_) => HGDIOBJ::null(),
    }
}

/// The palette each DC has selected (SelectPalette), by DC handle; the default palette when none.
static SELECTED_PALETTES: std::sync::Mutex<Vec<(HDC, HGDIOBJ)>> = std::sync::Mutex::new(Vec::new());

/// DEFAULT_PALETTE: the 20 static colors.
fn default_palette() -> HGDIOBJ {
    static DEFAULT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let raw = *DEFAULT.get_or_init(|| {
        const STATIC: [u32; 20] = [
            0x000000, 0x000080, 0x008000, 0x008080, 0x800000, 0x800080, 0x808000, 0xc0c0c0,
            0xc0dcc0, 0xf0caa6, 0xf0fbff, 0xa4a0a0, 0x808080, 0x0000ff, 0x00ff00, 0x00ffff,
            0xff0000, 0xff00ff, 0xffff00, 0xffffff,
        ];
        gdi32::lock()
            .objects
            .add(Object::Palette(STATIC.to_vec()))
            .to_raw()
    });
    HGDIOBJ::from_raw(raw)
}

/// LOGPALETTE: palVersion (0x300), palNumEntries, then the entries.
#[win32_derive::dllexport]
pub fn CreatePalette(ctx: &mut Context, plpal: u32) -> HGDIOBJ {
    let n = ctx.memory.read::<u16>(plpal + 2) as u32;
    let entries = (0..n)
        .map(|i| ctx.memory.read::<u32>(plpal + 4 + i * 4))
        .collect();
    gdi32::lock().objects.add(Object::Palette(entries))
}

/// Entries `iStart..iStart + cEntries` into `pPalEntries`; with a null buffer, how many the
/// palette has. 0 on failure.
#[win32_derive::dllexport]
pub fn GetPaletteEntries(
    ctx: &mut Context,
    hpal: HGDIOBJ,
    iStart: u32,
    cEntries: u32,
    pPalEntries: u32,
) -> u32 {
    let state = gdi32::lock();
    let Some(Object::Palette(entries)) = state.objects.get(hpal) else {
        return 0;
    };
    if pPalEntries == 0 {
        return entries.len() as u32;
    }
    let got = entries.iter().skip(iStart as usize).take(cEntries as usize);
    let mut n = 0;
    for (i, e) in got.enumerate() {
        ctx.memory.write::<u32>(pPalEntries + i as u32 * 4, *e);
        n += 1;
    }
    n
}

#[win32_derive::dllexport]
pub fn SetPaletteEntries(
    ctx: &mut Context,
    hpal: HGDIOBJ,
    iStart: u32,
    cEntries: u32,
    pPalEntries: u32,
) -> u32 {
    let mut state = gdi32::lock();
    let Some(Object::Palette(entries)) = state.objects.get_mut(hpal) else {
        return 0;
    };
    let mut n = 0;
    for i in 0..cEntries {
        let Some(e) = entries.get_mut((iStart + i) as usize) else {
            break;
        };
        *e = ctx.memory.read::<u32>(pPalEntries + i * 4);
        n += 1;
    }
    n
}

/// The DC's previous palette (the default palette at first), or null if `hpal` isn't one.
#[win32_derive::dllexport]
pub fn SelectPalette(_ctx: &mut Context, hdc: HDC, hpal: HGDIOBJ, _bForceBkgd: bool) -> HGDIOBJ {
    if !matches!(gdi32::lock().objects.get(hpal), Some(Object::Palette(_))) {
        return HGDIOBJ::null();
    }
    let default = default_palette();
    let mut selected = SELECTED_PALETTES.lock().unwrap();
    let prev = match selected.iter_mut().find(|(dc, _)| *dc == hdc) {
        Some((_, p)) => std::mem::replace(p, hpal),
        None => {
            selected.push((hdc, hpal));
            default
        }
    };
    prev
}

/// How many entries of the selected palette changed the system palette: none (the screen's
/// colors are DirectDraw's palette, or true color).
#[win32_derive::dllexport]
pub fn RealizePalette(_ctx: &mut Context, _hdc: HDC) -> u32 {
    0
}
