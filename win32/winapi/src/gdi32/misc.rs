use runtime::Context;

use crate::{gdi32::HDC, stub};

pub type HGDIOBJ = u32;

#[win32_derive::dllexport(stub)]
pub fn DeleteObject(_ctx: &mut Context, _ho: HGDIOBJ) -> bool {
    stub!(true)
}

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

/// SetStretchBltMode: the previous mode, BLACKONWHITE (1); blits don't use it.
#[win32_derive::dllexport]
pub fn SetStretchBltMode(_ctx: &mut Context, _hdc: HDC, _mode: i32) -> i32 {
    1
}

/// SYSPAL_STATIC: the system palette keeps its 20 static colors (Smacker asks before it sets
/// a palette).
#[win32_derive::dllexport]
pub fn GetSystemPaletteUse(_ctx: &mut Context, _hdc: HDC) -> u32 {
    1
}

/// The display has no system palette (it is true color): the previous use, SYSPAL_STATIC.
#[win32_derive::dllexport]
pub fn SetSystemPaletteUse(_ctx: &mut Context, _hdc: HDC, _use: u32) -> u32 {
    1
}

/// A DIB section's color table (8-bit palettized drawing): accepted; DIB sections here keep
/// the colors they were made with. Returns the number of entries set.
#[win32_derive::dllexport]
pub fn SetDIBColorTable(
    _ctx: &mut Context,
    _hdc: HDC,
    _iStart: u32,
    cEntries: u32,
    _prgbq: u32,
) -> u32 {
    log::debug!("SetDIBColorTable: {cEntries} entries (ignored)");
    cEntries
}
