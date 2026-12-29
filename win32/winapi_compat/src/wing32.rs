// SPDX-License-Identifier: LGPL-2.1-or-later
//! wing32.dll: WinG, the 1994 fast-blit library that Smacker (SMACKW32.DLL) and the games of
//! 1995-98 draw through: an 8-bit DIB section with a colour table, blitted 1:1 or stretched to a
//! window. As in Wine, every export is a thin forward to gdi32 (DIB sections, the DIB colour
//! table, BitBlt/StretchBlt), so what WinG draws is what winapi's GDI draws.
//!
//! Programs load it by name (LoadLibrary("WING32.DLL") and GetProcAddress): a layout opts in with
//! "dynamic wing32" (lib.rs DYNAMIC_EXPORTS).
// provenance: wine-port dlls/wing32/wing32.c (all ten exports, thin gdi32 forwards) (LGPL-2.1-or-later)
// Wine: dlls/wing32/wing32.c (all ten exports of wing32.spec).

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, COLORREF, HBITMAP, HBRUSH, HDC, HGDIOBJ},
};

/// Every export, for DYNAMIC_EXPORTS (lib.rs): programs find them with GetProcAddress.
pub const EXPORTS: &[&str] = &[
    "WinGBitBlt",
    "WinGCreateBitmap",
    "WinGCreateDC",
    "WinGCreateHalftoneBrush",
    "WinGCreateHalftonePalette",
    "WinGGetDIBColorTable",
    "WinGGetDIBPointer",
    "WinGRecommendDIBFormat",
    "WinGSetDIBColorTable",
    "WinGStretchBlt",
];

/// WinGCreateDC: a memory DC compatible with the screen.
// Wine: dlls/wing32/wing32.c WinGCreateDC (CreateCompatibleDC(0))
#[win32_derive::dllexport]
pub fn WinGCreateDC(ctx: &mut Context) -> HDC {
    gdi32::CreateCompatibleDC(ctx, HDC::null())
}

/// BITMAPINFOHEADER's size: what WinGRecommendDIBFormat writes.
const SIZEOF_BITMAPINFOHEADER: u32 = 40;

/// WinGRecommendDIBFormat: the format WinG recommends, an 8-bit 320x1 BI_RGB bottom-up DIB, into
/// the BITMAPINFOHEADER at `pbmi` (its colour table left as it is). FALSE for NULL.
// Wine: dlls/wing32/wing32.c WinGRecommendDIBFormat
#[win32_derive::dllexport]
pub fn WinGRecommendDIBFormat(ctx: &mut Context, pbmi: u32) -> bool {
    if pbmi == 0 {
        return false;
    }
    let mut h = Vec::with_capacity(SIZEOF_BITMAPINFOHEADER as usize);
    h.extend_from_slice(&SIZEOF_BITMAPINFOHEADER.to_le_bytes()); // biSize
    h.extend_from_slice(&320i32.to_le_bytes()); // biWidth
    h.extend_from_slice(&1i32.to_le_bytes()); // biHeight
    h.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    h.extend_from_slice(&8u16.to_le_bytes()); // biBitCount
    // biCompression (BI_RGB), biSizeImage, biXPelsPerMeter, biYPelsPerMeter, biClrUsed,
    // biClrImportant: all 0.
    h.extend_from_slice(&[0; 24]);
    if !crate::guest::write_bytes(&mut ctx.memory, pbmi, &h) {
        // Windows would fault writing the header.
        crate::guest::bad_pointer("WinGRecommendDIBFormat", pbmi);
        return false;
    }
    true
}

/// WinGCreateBitmap: a DIB section of the format at `pbmi` (DIB_RGB_COLORS), its bits'
/// address into `ppvBits`.
// Wine: dlls/wing32/wing32.c WinGCreateBitmap (CreateDIBSection(hdc, bmi, DIB_RGB_COLORS, bits,
// 0, 0))
#[win32_derive::dllexport]
pub fn WinGCreateBitmap(ctx: &mut Context, hdc: HDC, pbmi: u32, ppvBits: u32) -> HBITMAP {
    const DIB_RGB_COLORS: u32 = 0;
    gdi32::CreateDIBSection(
        ctx,
        hdc,
        Ptr::new(pbmi),
        DIB_RGB_COLORS,
        Ptr::new(ppvBits),
        0,
        0,
    )
}

/// GetObject's DIBSECTION: its size, and where its BITMAPINFOHEADER (dsBmih) and the bits'
/// address (dsBm.bmBits) are.
const SIZEOF_DIBSECTION: u32 = 84;
const DIBSECTION_BMBITS: usize = 20;
const DIBSECTION_BMIH: usize = 24;

/// WinGGetDIBPointer: a DIB section's bits, its BITMAPINFOHEADER into `pbmi` (unless NULL).
/// NULL for anything that isn't a DIB section.
// Wine: dlls/wing32/wing32.c WinGGetDIBPointer (GetObjectW(hbmp, sizeof(DIBSECTION)) must be a
// whole DIBSECTION; then bmi->bmiHeader = ds.dsBmih, return ds.dsBm.bmBits)
#[win32_derive::dllexport]
pub fn WinGGetDIBPointer(ctx: &mut Context, hbmp: HBITMAP, pbmi: u32) -> u32 {
    let state = gdi32::lock();
    let Some(gdi32::Object::Bitmap(bmp)) = state.objects.get(hbmp) else {
        return 0;
    };
    // (out: any non-NULL address; the bytes come back here, not through guest memory.)
    let (n, ds) = crate::hooks::gdi32_bitmap_object(bmp, SIZEOF_DIBSECTION, 1);
    drop(state);
    if n != SIZEOF_DIBSECTION {
        return 0;
    }
    let field = |at: usize, len: usize| ds.get(at..at.saturating_add(len));
    let bits = field(DIBSECTION_BMBITS, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes);
    if pbmi != 0 {
        let header = field(DIBSECTION_BMIH, SIZEOF_BITMAPINFOHEADER as usize).unwrap_or_default();
        if !crate::guest::write_bytes(&mut ctx.memory, pbmi, header) {
            crate::guest::bad_pointer("WinGGetDIBPointer", pbmi);
        }
    }
    bits
}

/// WinGSetDIBColorTable: SetDIBColorTable on the DIB section selected into `hdc`.
// Wine: dlls/wing32/wing32.c WinGSetDIBColorTable (SetDIBColorTable(hdc, start, end, colors):
// the third argument, though named `end`, is the count)
#[win32_derive::dllexport]
pub fn WinGSetDIBColorTable(
    ctx: &mut Context,
    hdc: HDC,
    iStart: u32,
    cEntries: u32,
    prgbq: u32,
) -> u32 {
    gdi32::SetDIBColorTable(ctx, hdc, iStart, cEntries, prgbq)
}

/// WinGGetDIBColorTable: GetDIBColorTable of the DIB section selected into `hdc`.
// Wine: dlls/wing32/wing32.c WinGGetDIBColorTable (GetDIBColorTable(hdc, start, end, colors))
#[win32_derive::dllexport]
pub fn WinGGetDIBColorTable(
    ctx: &mut Context,
    hdc: HDC,
    iStart: u32,
    cEntries: u32,
    prgbq: u32,
) -> u32 {
    gdi32::GetDIBColorTable(ctx, hdc, iStart, cEntries, prgbq)
}

/// WinGCreateHalftonePalette: the screen's halftone palette.
// Wine: dlls/wing32/wing32.c WinGCreateHalftonePalette (CreateHalftonePalette of GetDC(0))
#[win32_derive::dllexport]
pub fn WinGCreateHalftonePalette(ctx: &mut Context) -> HGDIOBJ {
    gdi32::CreateHalftonePalette(ctx, HDC::null())
}

/// WinGCreateHalftoneBrush: a solid brush of the colour; the dither type is ignored, as Wine
/// ignores it (no dithered brush: the display is true colour).
// Wine: dlls/wing32/wing32.c WinGCreateHalftoneBrush (CreateSolidBrush(color))
#[win32_derive::dllexport]
pub fn WinGCreateHalftoneBrush(
    ctx: &mut Context,
    _hdc: HDC,
    crColor: COLORREF,
    _type: i32,
) -> HBRUSH {
    gdi32::CreateSolidBrush(ctx, crColor)
}

/// WinGStretchBlt: StretchBlt SRCCOPY in COLORONCOLOR mode, the destination DC's own mode put
/// back after.
// Wine: dlls/wing32/wing32.c WinGStretchBlt (SetStretchBltMode(hdcDst, COLORONCOLOR), StretchBlt
// SRCCOPY, SetStretchBltMode(hdcDst, old))
#[win32_derive::dllexport]
pub fn WinGStretchBlt(
    ctx: &mut Context,
    hdcDst: HDC,
    xDst: i32,
    yDst: i32,
    widthDst: i32,
    heightDst: i32,
    hdcSrc: HDC,
    xSrc: i32,
    ySrc: i32,
    widthSrc: i32,
    heightSrc: i32,
) -> bool {
    const SRCCOPY: u32 = 0x00cc_0020;
    let old = gdi32::SetStretchBltMode(ctx, hdcDst, gdi32::COLORONCOLOR);
    let ret = gdi32::StretchBlt(
        ctx, hdcDst, xDst, yDst, widthDst, heightDst, hdcSrc, xSrc, ySrc, widthSrc, heightSrc,
        SRCCOPY,
    );
    // (An unknown DC's old mode is 0, which Wine passes back too: ERROR_INVALID_PARAMETER.)
    gdi32::SetStretchBltMode(ctx, hdcDst, old);
    ret
}

/// WinGBitBlt: BitBlt SRCCOPY.
// Wine: dlls/wing32/wing32.c WinGBitBlt
#[win32_derive::dllexport]
pub fn WinGBitBlt(
    ctx: &mut Context,
    hdcDst: HDC,
    xDst: i32,
    yDst: i32,
    width: i32,
    height: i32,
    hdcSrc: HDC,
    xSrc: i32,
    ySrc: i32,
) -> bool {
    const SRCCOPY: u32 = 0x00cc_0020;
    gdi32::BitBlt(
        ctx, hdcDst, xDst, yDst, width, height, hdcSrc, xSrc, ySrc, SRCCOPY,
    )
}

#[cfg(test)]
#[path = "wing32_tests.rs"]
mod tests;
