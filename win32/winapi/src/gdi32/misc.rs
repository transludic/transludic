use runtime::Context;

use crate::gdi32::HDC;

pub type HGDIOBJ = u32;

#[win32_derive::dllexport]
pub fn GetSystemPaletteEntries(
    ctx: &mut Context,
    _hdc: HDC,
    iStart: u32,
    cEntries: u32,
    pPalEntries: crate::Ptr<u8>,
) -> u32 {
    // PALETTEENTRY { peRed, peGreen, peBlue, peFlags }: report a gray ramp.
    let mut addr = pPalEntries.addr;
    for i in iStart..iStart + cEntries {
        let level = (i & 0xff) as u8;
        for value in [level, level, level, 0] {
            ctx.memory.write::<u8>(addr, value);
            addr += 1;
        }
    }
    cEntries
}

#[derive(Debug, win32_derive::ABIEnum)]
pub enum GetDeviceCapsArg {
    DRIVERVERSION = 0,
    TECHNOLOGY = 2,
    HORZSIZE = 4,
    VERTSIZE = 6,
    HORZRES = 8,
    VERTRES = 10,
    BITSPIXEL = 12,
    PLANES = 14,
    NUMBRUSHES = 16,
    NUMPENS = 18,
    NUMMARKERS = 20,
    NUMFONTS = 22,
    NUMCOLORS = 24,
    PDEVICESIZE = 26,
    CURVECAPS = 28,
    LINECAPS = 30,
    POLYGONALCAPS = 32,
    TEXTCAPS = 34,
    CLIPCAPS = 36,
    RASTERCAPS = 38,
    ASPECTX = 40,
    ASPECTY = 42,
    ASPECTXY = 44,
    LOGPIXELSX = 88,
    LOGPIXELSY = 90,
    SIZEPALETTE = 104,
    NUMRESERVED = 106,
    COLORRES = 108,
    PHYSICALWIDTH = 110,
    PHYSICALHEIGHT = 111,
    PHYSICALOFFSETX = 112,
    PHYSICALOFFSETY = 113,
    SCALINGFACTORX = 114,
    SCALINGFACTORY = 115,
    VREFRESH = 116,
    DESKTOPVERTRES = 117,
    DESKTOPHORZRES = 118,
    BLTALIGNMENT = 119,
}

// provenance: wine-data dlls/win32u/driver.c nulldrv_GetDeviceCaps (the constants) (LGPL-2.1-or-later)
// Wine: dlls/win32u/driver.c nulldrv_GetDeviceCaps
#[win32_derive::dllexport]
pub fn GetDeviceCaps(_ctx: &mut Context, hdc: HDC, index: Result<GetDeviceCapsArg, u32>) -> i32 {
    // Wine: dlls/win32u/dc.c NtGdiGetDeviceCaps (the display driver's answers, nulldrv_GetDeviceCaps).
    // An index not in the enum (SHADEBLENDCAPS 120, COLORMGMTCAPS 121, a garbage one): 0, as
    // for the known ones not answered.
    if super::lock().dcs.get(hdc).is_none() {
        // (get_dc_ptr: an unknown DC is 0, ERROR_INVALID_HANDLE)
        crate::kernel32::set_last_error(6);
        return 0;
    }
    let index = match index {
        Ok(index) => index,
        Err(index) => {
            log::warn!("GetDeviceCaps({index}): 0");
            return 0;
        }
    };
    // Wine: dlls/gdi32/metadc.c METADC_GetDeviceCaps: a WMF DC answers TECHNOLOGY DT_METAFILE
    // and 0 for everything else. (An EMF DC answers for its reference device: the display.)
    if super::metafile::meta_kind(hdc) == Some(super::metafile::MetaKind::Wmf) {
        const DT_METAFILE: i32 = 5;
        return match index {
            GetDeviceCapsArg::TECHNOLOGY => DT_METAFILE,
            _ => 0,
        };
    }
    device_caps(index)
}

/// The display's capabilities (every DC answers for it).
pub(crate) fn device_caps(index: GetDeviceCapsArg) -> i32 {
    use GetDeviceCapsArg::*;
    match index {
        // Wine: dlls/win32u/driver.c nulldrv_GetDeviceCaps: HORZSIZE/VERTSIZE in millimetres
        // from the resolution and LOGPIXELS (muldiv(res, 254, dpi * 10)).
        HORZSIZE => super::muldiv(
            device_caps(HORZRES),
            254,
            device_caps(LOGPIXELSX).wrapping_mul(10),
        ),
        VERTSIZE => super::muldiv(
            device_caps(VERTRES),
            254,
            device_caps(LOGPIXELSY).wrapping_mul(10),
        ),
        // Wine: dlls/win32u/driver.c nulldrv_GetDeviceCaps's constants.
        DRIVERVERSION => 0x4000,
        TECHNOLOGY => 1, // DT_RASDISPLAY
        NUMBRUSHES | NUMPENS => -1,
        CLIPCAPS => 1, // CP_RECTANGLE
        ASPECTX | ASPECTY => 36,
        ASPECTXY => 51, // (int)(hypot(36, 36) + 0.5)
        NUMRESERVED => 20,
        NUMCOLORS => -1i32, // true color
        BITSPIXEL => 32,
        PLANES => 1,
        LOGPIXELSX | LOGPIXELSY => 96,
        HORZRES | DESKTOPHORZRES => 1024,
        VERTRES | DESKTOPVERTRES => 768,
        VREFRESH => 60,
        RASTERCAPS => 0x7e99, // bitblt, DIBs, stretchblt...
        // CC_CIRCLES | CC_PIE | CC_CHORD | CC_ELLIPSES | CC_WIDE | CC_STYLED | CC_WIDESTYLED |
        // CC_INTERIORS | CC_ROUNDRECT
        CURVECAPS => 511,
        // LC_POLYLINE | LC_MARKER | LC_POLYMARKER | LC_WIDE | LC_STYLED | LC_WIDESTYLED |
        // LC_INTERIORS
        LINECAPS => 254,
        // PC_POLYGON | PC_RECTANGLE | PC_WINDPOLYGON | PC_SCANLINE | PC_WIDE | PC_STYLED |
        // PC_WIDESTYLED | PC_INTERIORS
        POLYGONALCAPS => 255,
        _ => {
            log::warn!("GetDeviceCaps({index:?}): 0");
            0
        }
    }
}

/// GetPixel: the colour of the pixel at logical (x, y) of the DC's bitmap, as a COLORREF
/// (0x00BBGGRR: a palette bitmap's entry, a 16-bit pixel's fields scaled up to 8 bits).
/// CLR_INVALID for an unknown DC or a point (after the DC's mapping) outside the bitmap. A
/// window DC reads the window's surface; a screen DC is refused (faked).
// provenance: wine-informed dlls/win32u/dibdrv/graphics.c dibdrv_GetPixel
// Wine: dlls/win32u/painting.c NtGdiGetPixel (unknown DC: CLR_INVALID), dlls/win32u/dibdrv/
// graphics.c dibdrv_GetPixel (lp_to_dp, outside the DIB: CLR_INVALID, else pixel_to_colorref)
#[win32_derive::dllexport]
pub fn GetPixel(ctx: &mut Context, hdc: HDC, x: i32, y: i32) -> u32 {
    const CLR_INVALID: u32 = 0xffff_ffff;
    let state = super::lock();
    let Some(dc) = state.dcs.get(hdc) else {
        return CLR_INVALID;
    };
    if dc.meta.is_some() {
        // A metafile DC has no surface to read (Wine: a WMF DC isn't a win32u DC; an EMF DC's
        // driver has no GetPixel, nulldrv's is CLR_INVALID; metafile.c 3852-3866). Its 1x1
        // default bitmap has no pixels behind it (issue 1886: guest address 0 was read).
        return CLR_INVALID;
    }
    if dc.display {
        // A screen DC (GetDC(NULL), CreateDC("DISPLAY")) is a memory DC here, with no screen
        // behind it to read; Wine reads the screen.
        drop(state);
        crate::faked::faked!(
            kind: "refused",
            "gdi32",
            "GetPixel on a screen DC: CLR_INVALID (no screen surface to read)"
        );
        return CLR_INVALID;
    }
    let p = dc.mapping.lp_to_dp(crate::POINT { x, y });
    let bmp = dc.bitmap.1.clone();
    drop(state);
    let (Ok(px), Ok(py)) = (u32::try_from(p.x), u32::try_from(p.y)) else {
        return CLR_INVALID;
    };
    if px >= bmp.width || py >= bmp.height {
        return CLR_INVALID;
    }
    let row_y = if bmp.is_bottom_up {
        bmp.height.saturating_sub(py).saturating_sub(1)
    } else {
        py
    };
    // Only that row of the bits is read.
    let stride = bmp.stride();
    let Some(row) = row_y
        .checked_mul(stride)
        .and_then(|off| bmp.pixels.checked_add(off))
        .and_then(|addr| crate::guest::bytes(&ctx.memory, addr, stride as usize))
    else {
        return CLR_INVALID;
    };
    let mut rgba = [0u8; 4];
    bmp.read_pixels(row, 0, px, px.saturating_add(1), &mut rgba);
    let [r, g, b, _] = rgba;
    u32::from_le_bytes([r, g, b, 0])
}

/// The system palette's use, process-wide (Wine keeps one SystemPaletteUse): SYSPAL_STATIC
/// (1) at first.
static SYSTEM_PALETTE_USE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// Wine: dlls/win32u/palette.c NtGdiGetSystemPaletteUse: the stored use, whatever the DC
/// (Smacker asks before it sets a palette).
#[win32_derive::dllexport]
pub fn GetSystemPaletteUse(_ctx: &mut Context, _hdc: HDC) -> u32 {
    SYSTEM_PALETTE_USE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Wine: dlls/win32u/palette.c NtGdiSetSystemPaletteUse: SYSPAL_ERROR (0) for a DC without
/// RC_PALETTE in its RASTERCAPS (the true-color display's) or an unknown use; else the
/// previous use, and the new one is stored.
#[win32_derive::dllexport]
pub fn SetSystemPaletteUse(ctx: &mut Context, hdc: HDC, use_: u32) -> u32 {
    const RC_PALETTE: i32 = 0x100;
    let caps = GetDeviceCaps(ctx, hdc, Ok(GetDeviceCapsArg::RASTERCAPS));
    if caps & RC_PALETTE == 0 {
        return 0; // SYSPAL_ERROR
    }
    match use_ {
        // SYSPAL_STATIC, SYSPAL_NOSTATIC, SYSPAL_NOSTATIC256
        1 | 2 | 3 => SYSTEM_PALETTE_USE.swap(use_, std::sync::atomic::Ordering::Relaxed),
        _ => 0,
    }
}

/// The color table of the DIB section selected into a DC: its entries (biClrUsed: a DIB of 8
/// bits or fewer has one, any other bitmap none).
fn dib_color_count(b: &crate::bitmap_format::Bitmap) -> u32 {
    if b.dib && b.bit_count <= 8 {
        b.palette.len() as u32
    } else {
        0
    }
}

/// Wine: dlls/gdi32/objects.c SetDIBColorTable (win32u dib.c set_dib_dc_color_table): the
/// entries from `iStart` of the selected DIB section's color table that it has, their count;
/// 0 for an unknown DC or a bitmap without a color table.
#[win32_derive::dllexport]
pub fn SetDIBColorTable(
    ctx: &mut Context,
    hdc: HDC,
    iStart: u32,
    cEntries: u32,
    prgbq: u32,
) -> u32 {
    let mut gdi = super::lock();
    let Some(dc) = gdi.dcs.get(hdc) else {
        return 0;
    };
    let (hbitmap, bitmap) = (dc.bitmap.0, dc.bitmap.1.clone());
    let used = dib_color_count(&bitmap);
    if iStart >= used {
        return 0;
    }
    let n = cEntries.min(used.saturating_sub(iStart));
    let mut b = crate::bitmap_format::Bitmap {
        width: bitmap.width,
        height: bitmap.height,
        is_bottom_up: bitmap.is_bottom_up,
        bit_count: bitmap.bit_count,
        palette: bitmap.palette.clone(),
        pixels: bitmap.pixels,
        bgrx: bitmap.bgrx,
        masks: bitmap.masks,
        bitfields: bitmap.bitfields,
        dib: bitmap.dib,
        foreign_bits: bitmap.foreign_bits,
        pitch: bitmap.pitch,
    };
    for i in 0..n {
        let [blue, green, red, _]: [u8; 4] = ctx.memory.read(prgbq.wrapping_add(i.wrapping_mul(4)));
        if let Some(c) = b.palette.get_mut(iStart.saturating_add(i) as usize) {
            *c = super::COLORREF::from_rgb(red, green, blue);
        }
    }
    // The new table goes to the bitmap object and to the DC that has it selected.
    let b = std::sync::Arc::new(b);
    if let Some(super::Object::Bitmap(obj)) = gdi.objects.get_mut(hbitmap) {
        *obj = b.clone();
    }
    if let Some(dc) = gdi.dcs.get_mut(hdc) {
        dc.bitmap.1 = b;
    }
    n
}

/// Wine: dlls/gdi32/objects.c GetDIBColorTable (win32u dib.c get_dib_dc_color_table): the
/// entries from `iStart` of the selected DIB section's color table, as RGBQUADs, their count;
/// 0 for an unknown DC or a bitmap without a color table.
#[win32_derive::dllexport]
pub fn GetDIBColorTable(
    ctx: &mut Context,
    hdc: HDC,
    iStart: u32,
    cEntries: u32,
    prgbq: u32,
) -> u32 {
    let gdi = super::lock();
    let Some(dc) = gdi.dcs.get(hdc) else {
        return 0;
    };
    let bitmap = dc.bitmap.1.clone();
    drop(gdi);
    let used = dib_color_count(&bitmap);
    if iStart >= used {
        return 0;
    }
    let n = cEntries.min(used.saturating_sub(iStart));
    for i in 0..n {
        let [r, g, b] = bitmap
            .palette
            .get(iStart.saturating_add(i) as usize)
            .map_or([0; 3], |c| c.to_rgb());
        ctx.memory
            .write::<[u8; 4]>(prgbq.wrapping_add(i.wrapping_mul(4)), [b, g, r, 0]);
    }
    n
}

#[cfg(test)]
#[path = "pixel_tests.rs"]
mod pixel_tests;
