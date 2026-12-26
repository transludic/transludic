use runtime::Context;

use crate::gdi32::HDC;

pub type HGDIOBJ = u32;

/// Whether the display is in a palette mode (8 bits per pixel or fewer: a DirectDraw
/// SetDisplayMode's or ChangeDisplaySettings').
pub(crate) fn palettized() -> bool {
    crate::user32::display_mode().2 <= 8
}

/// The current DirectDraw object's newest primary surface's palette, as the 256 colours it
/// shows (ddraw Palette::color), if it has one.
fn primary_palette_colours() -> Option<Vec<u32>> {
    const DDSCAPS_PRIMARYSURFACE: u32 = 0x200;
    let st = crate::ddraw::state();
    let generation = st.ddraw.try_borrow().ok()?.as_ref()?.generation;
    let surfaces = st.surf.try_borrow().ok()?;
    let primary = surfaces
        .values()
        .filter_map(|s| {
            let b = s.try_borrow().ok()?;
            (b.ddraw_generation == generation
                && b.desc.ddsCaps.dwCaps.bits() & DDSCAPS_PRIMARYSURFACE != 0)
                .then_some((b.serial, s))
        })
        .max_by_key(|&(serial, _)| serial)?
        .1
        .clone();
    drop(surfaces);
    let palette = primary.try_borrow().ok()?.palette.clone()?;
    let palette = palette.try_borrow().ok()?;
    Some(
        (0..256)
            .map(|i| {
                let (r, g, b) = palette.color(i);
                u32::from_le_bytes([r, g, b, 0])
            })
            .collect(),
    )
}

// provenance: wine-informed dlls/gdi32/objects.c GetSystemPaletteEntries, dlls/win32u/palette.c nulldrv_GetSystemPaletteEntries
/// True colour (GetDeviceCaps RASTERCAPS without RC_PALETTE): there is no system palette, so the
/// answer is 0 for any DC, even an invalid handle. The entries are filled all the same (Wine:
/// dlls/gdi32/objects.c GetSystemPaletteEntries; gdi32 tests palette.c
/// check_system_palette_entries): 0-9 are DEFAULT_PALETTE's first 10 colours, 246-255 its last
/// 10, the rest black (flags 0); a NULL buffer or a start past 255 writes nothing, and a range
/// past 255 is cut there.
///
/// A palette mode (8 bits per pixel; Wine's true-colour display has none, so this follows
/// Windows: GetSystemPaletteEntries docs, "retrieves a range of palette entries from the system
/// palette"): the system palette's 256 entries. A NULL buffer answers 256; otherwise the
/// entries written (the range cut at 256). 0-9 and 246-255 are the static colours; 10-245 the
/// DirectDraw primary surface's palette (the hardware palette a full-screen program sets), black
/// when it has none (faked!: a GDI RealizePalette doesn't change them).
#[win32_derive::dllexport]
pub fn GetSystemPaletteEntries(
    ctx: &mut Context,
    _hdc: HDC,
    iStart: u32,
    cEntries: u32,
    pPalEntries: crate::Ptr<u8>,
) -> u32 {
    const SYSTEM: u32 = 256;
    let palettized = palettized();
    let addr = pPalEntries.addr;
    if addr == 0 {
        return if palettized { SYSTEM } else { 0 };
    }
    if iStart >= SYSTEM {
        return 0;
    }
    let count = cEntries.min(SYSTEM.saturating_sub(iStart));
    let stock = super::default_palette();
    let statics: Vec<u32> = match super::lock().objects.get(stock) {
        Some(super::Object::Palette(e)) => e.clone(),
        _ => Vec::new(),
    };
    let middle = if palettized {
        let colours = primary_palette_colours();
        if colours.is_none() {
            crate::faked::faked!(
                "gdi32",
                "GetSystemPaletteEntries in a palette mode without a DirectDraw primary palette: entries 10-245 black (GDI RealizePalette doesn't set them)"
            );
        }
        colours
    } else {
        None
    };
    let len = (count as usize).saturating_mul(4);
    let Some(out) = crate::guest::user_bytes_mut(&mut ctx.memory, addr, len) else {
        crate::faked::faked!(
            "gdi32",
            "GetSystemPaletteEntries into an unwritable buffer: nothing written (Windows faults)"
        );
        return 0;
    };
    for (k, entry) in out.chunks_exact_mut(4).enumerate() {
        let i = (iStart as usize).saturating_add(k);
        let colour = match i {
            0..=9 => statics.get(i),
            246..=255 => statics.get(i.saturating_sub(236)),
            _ => middle.as_ref().and_then(|m| m.get(i)),
        };
        let bytes = colour.copied().unwrap_or(0).to_le_bytes();
        for (d, s) in entry.iter_mut().zip(bytes) {
            *d = s;
        }
    }
    if palettized { count } else { 0 }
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
    COLORMGMTCAPS = 121,
}

// provenance: wine-data dlls/win32u/driver.c nulldrv_GetDeviceCaps (the constants) (LGPL-2.1-or-later)
// Wine: dlls/win32u/driver.c nulldrv_GetDeviceCaps
#[win32_derive::dllexport]
pub fn GetDeviceCaps(_ctx: &mut Context, hdc: HDC, index: Result<GetDeviceCapsArg, u32>) -> i32 {
    // Wine: dlls/win32u/dc.c NtGdiGetDeviceCaps (the display driver's answers, nulldrv_GetDeviceCaps).
    // An index not in the enum (SHADEBLENDCAPS 120, a garbage one): 0, as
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
        // Microsoft's GetDeviceCaps docs: NUMCOLORS is the device's colour table entries at 8
        // bits per pixel or fewer (the 20 static colours), -1 above; SIZEPALETTE the system
        // palette's entries, with RC_PALETTE in RASTERCAPS. Wine's true-colour display has no
        // palette mode (SIZEPALETTE 0); its BITSPIXEL is the display depth (nulldrv_GetDeviceCaps
        // get_display_depth).
        NUMCOLORS if palettized() => 20,
        NUMCOLORS => -1i32, // true color
        SIZEPALETTE if palettized() => 256,
        BITSPIXEL if palettized() => 8,
        BITSPIXEL => 32,
        PLANES => 1,
        LOGPIXELSX | LOGPIXELSY => 96,
        HORZRES | DESKTOPHORZRES => 1024,
        VERTRES | DESKTOPVERTRES => 768,
        VREFRESH => 60,
        RASTERCAPS if palettized() => 0x7e99 | 0x100, // RC_PALETTE
        RASTERCAPS => 0x7e99,                         // bitblt, DIBs, stretchblt...
        // CC_CIRCLES | CC_PIE | CC_CHORD | CC_ELLIPSES | CC_WIDE | CC_STYLED | CC_WIDESTYLED |
        // CC_INTERIORS | CC_ROUNDRECT
        CURVECAPS => 511,
        // LC_POLYLINE | LC_MARKER | LC_POLYMARKER | LC_WIDE | LC_STYLED | LC_WIDESTYLED |
        // LC_INTERIORS
        LINECAPS => 254,
        // PC_POLYGON | PC_RECTANGLE | PC_WINDPOLYGON | PC_SCANLINE | PC_WIDE | PC_STYLED |
        // PC_WIDESTYLED | PC_INTERIORS
        POLYGONALCAPS => 255,
        // CM_GAMMA_RAMP: SetDeviceGammaRamp works (Microsoft: GetDeviceCaps).
        COLORMGMTCAPS => 2,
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

/// Wine: dlls/gdi32/objects.c GetColorSpace (stub returning 0; ICM color spaces are not
/// implemented here).
#[win32_derive::dllexport]
pub fn GetColorSpace(_ctx: &mut Context, _hdc: HDC) -> u32 {
    crate::faked::faked!(
        "gdi32",
        "GetColorSpace: ICM color spaces are not implemented, returning NULL"
    );
    0
}

/// Wine: dlls/gdi32/dc.c SetMapperFlags: sets the font mapper aspect-ratio flags on `hdc` and
/// returns the previous value, or GDI_ERROR (0xffffffff) for an invalid DC.
// provenance: wine-informed dlls/gdi32/dc.c SetMapperFlags
#[win32_derive::dllexport]
pub fn SetMapperFlags(_ctx: &mut Context, hdc: HDC, flags: u32) -> u32 {
    const GDI_ERROR: u32 = 0xffff_ffff;
    const META_SETMAPPERFLAGS: u16 = 0x0231;
    const EMR_SETMAPPERFLAGS: u32 = 16;
    if let Some(r) = super::metafile::record_setter(
        hdc,
        (META_SETMAPPERFLAGS, &[flags as u16, (flags >> 16) as u16]),
        (EMR_SETMAPPERFLAGS, &[flags]),
    ) {
        return r;
    }
    let mut gdi = super::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        return GDI_ERROR;
    };
    std::mem::replace(&mut dc.mapper_flags, flags)
}

/// SetColorAdjustment: a COLORADJUSTMENT whose caSize is 24 is stored on the DC for
/// GetColorAdjustment (Windows behaviour; Wine: dlls/win32u/gdiobj.c NtGdiSetColorAdjustment is a
/// FALSE stub). The field ranges aren't checked.
// provenance: wine-informed dlls/win32u/gdiobj.c SetColorAdjustment
#[win32_derive::dllexport]
pub fn SetColorAdjustment(ctx: &mut Context, hdc: HDC, lpca: u32) -> bool {
    if lpca == 0 {
        return false;
    }
    let Some(bytes) = crate::guest::user_bytes(&ctx.memory, lpca, 24) else {
        crate::guest::bad_pointer("SetColorAdjustment", lpca);
        return false;
    };
    let Ok(arr) = <[u8; 24]>::try_from(bytes) else {
        return false;
    };
    let size = u16::from_le_bytes([arr[0], arr[1]]);
    if size != 24 {
        return false;
    }
    let mut gdi = super::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        return false;
    };
    dc.color_adjustment = arr;
    drop(gdi);
    crate::faked::faked!(
        "gdi32",
        "SetColorAdjustment: stored on DC for GetColorAdjustment, not applied to HALFTONE StretchBlt"
    );
    true
}

/// GetColorAdjustment: copies the DC's COLORADJUSTMENT (the identity default if never set) into
/// `lpca` (Windows behaviour; Wine: dlls/win32u/gdiobj.c NtGdiGetColorAdjustment is a FALSE stub).
// provenance: wine-informed dlls/win32u/gdiobj.c GetColorAdjustment
#[win32_derive::dllexport]
pub fn GetColorAdjustment(ctx: &mut Context, hdc: HDC, lpca: u32) -> bool {
    if lpca == 0 {
        return false;
    }
    let ca = {
        let gdi = super::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        dc.color_adjustment
    };
    if !crate::guest::write_user(&mut ctx.memory, lpca, &ca) {
        crate::guest::bad_pointer("GetColorAdjustment", lpca);
        return false;
    }
    true
}

#[cfg(test)]
#[path = "pixel_tests.rs"]
mod pixel_tests;
