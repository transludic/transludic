use runtime::Context;

use crate::{gdi32::HDC, stub};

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
        _ => {
            log::warn!("GetDeviceCaps({index:?}): 0");
            0
        }
    }
}

/// GetPixel: CLR_INVALID (there is no readable surface behind a DC here).
#[win32_derive::dllexport(stub)]
pub fn GetPixel(_ctx: &mut Context, _hdc: HDC, _x: i32, _y: i32) -> u32 {
    stub!(0xffff_ffffu32)
}

// provenance: wine-informed dlls/gdi32/dc.c SetStretchBltMode, GetStretchBltMode (LGPL-2.1-or-later)
/// SetStretchBltMode: the DC's previous mode. A mode outside BLACKONWHITE..=HALFTONE is 0 with
/// ERROR_INVALID_PARAMETER, an unknown DC 0. StretchBlt shrinks by it (bitmap.rs).
// Wine: dlls/gdi32/dc.c SetStretchBltMode (mode <= 0 || mode > MAXSTRETCHBLTMODE:
// ERROR_INVALID_PARAMETER, 0; no DC attributes: 0; else the old dc_attr->stretch_blt_mode)
#[win32_derive::dllexport]
pub fn SetStretchBltMode(_ctx: &mut Context, hdc: HDC, mode: i32) -> i32 {
    if !(super::BLACKONWHITE..=super::HALFTONE).contains(&mode) {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    match super::lock().dcs.get_mut(hdc) {
        Some(dc) => std::mem::replace(&mut dc.stretch_mode, mode),
        None => 0,
    }
}

/// GetStretchBltMode: the DC's mode (BLACKONWHITE until set), 0 for an unknown DC.
// Wine: dlls/gdi32/dc.c GetStretchBltMode (dc_attr->stretch_blt_mode, 0 without a DC)
#[win32_derive::dllexport]
pub fn GetStretchBltMode(_ctx: &mut Context, hdc: HDC) -> i32 {
    super::lock().dcs.get(hdc).map_or(0, |dc| dc.stretch_mode)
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
        dib: bitmap.dib,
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
