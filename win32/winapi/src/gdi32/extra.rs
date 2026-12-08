//! gdi32 functions Unreal's Window.dll and WinDrv.dll use: object creation for their
//! windows (brushes, bitmaps, fonts) and the DIB section SoftDrv renders into.

use runtime::Context;

use crate::{
    Ptr,
    bitmap_format::Bitmap,
    gdi32::{self, Brush, COLORREF, HBITMAP, HDC, HGDIOBJ, Object},
    kernel32,
};

#[win32_derive::dllexport]
pub fn CreateSolidBrush(_ctx: &mut Context, color: COLORREF) -> HGDIOBJ {
    gdi32::lock().objects.add(Object::Brush(Brush(color)))
}

#[win32_derive::dllexport]
pub fn CreatePatternBrush(_ctx: &mut Context, _hbm: HBITMAP) -> HGDIOBJ {
    gdi32::lock()
        .objects
        .add(Object::Brush(Brush(COLORREF::from_rgb(0x80, 0x80, 0x80))))
}

fn new_bitmap(ctx: &mut Context, w: u32, h: u32) -> HBITMAP {
    let pixels = kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, (w * h * 4).max(4));
    gdi32::lock()
        .new_bitmap_handle(Bitmap::new_simple(w, h, pixels))
        .0
}

/// Monochrome and device bitmaps (patterns, icons): their contents aren't needed.
#[win32_derive::dllexport]
pub fn CreateBitmap(
    ctx: &mut Context,
    nWidth: i32,
    nHeight: i32,
    _nPlanes: u32,
    _nBitCount: u32,
    _lpBits: u32,
) -> HBITMAP {
    new_bitmap(ctx, nWidth.max(1) as u32, nHeight.max(1) as u32)
}

#[win32_derive::dllexport]
pub fn CreateDIBitmap(
    ctx: &mut Context,
    _hdc: HDC,
    pbmih: u32,
    _flInit: u32,
    _pjBits: u32,
    _pbmi: u32,
    _iUsage: u32,
) -> HBITMAP {
    // BITMAPINFOHEADER: size, width, height (negative = top-down)
    let w = ctx.memory.read::<i32>(pbmih + 4).unsigned_abs().max(1);
    let h = ctx.memory.read::<i32>(pbmih + 8).unsigned_abs().max(1);
    new_bitmap(ctx, w, h)
}

/// A DIB the application draws into directly: its pixels live in guest memory and are
/// returned through ppvBits.
#[win32_derive::dllexport]
pub fn CreateDIBSection(
    ctx: &mut Context,
    _hdc: HDC,
    pbmi: Ptr<u8>,
    usage: u32,
    ppvBits: Ptr<u32>,
    _hSection: u32,
    _offset: u32,
) -> HBITMAP {
    if usage != 0 {
        log::warn!("CreateDIBSection: palette usage {usage}");
    }
    // Wine: dlls/win32u/dib.c bitmapinfoheader_from_user_bitmapinfo: a header that is neither a
    // BITMAPCOREHEADER nor at least a BITMAPINFOHEADER is refused (NULL).
    let size = ctx.memory.read::<u32>(pbmi.addr);
    if size != 12 && size < 40 {
        return HBITMAP::null();
    }
    let (mut bitmap, _) = Bitmap::parse(&ctx.memory[pbmi.addr..]);
    let size = bitmap.stride() * bitmap.height;
    let pixels = kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, size.max(4));
    ctx.memory[pixels..][..size as usize].fill(0);
    bitmap.pixels = pixels;
    bitmap.dib = true;
    log::info!("CreateDIBSection: {bitmap:?}");
    if ppvBits.addr != 0 {
        ctx.memory.write::<u32>(ppvBits.addr, pixels);
    }
    gdi32::lock().new_bitmap_handle(bitmap).0
}

#[win32_derive::dllexport]
pub fn CreateFontW(
    _ctx: &mut Context,
    _cHeight: i32,
    _cWidth: i32,
    _cEscapement: i32,
    _cOrientation: i32,
    _cWeight: i32,
    _bItalic: u32,
    _bUnderline: u32,
    _bStrikeOut: u32,
    _iCharSet: u32,
    _iOutPrecision: u32,
    _iClipPrecision: u32,
    _iQuality: u32,
    _iPitchAndFamily: u32,
    _pszFaceName: u32,
) -> HGDIOBJ {
    gdi32::lock().objects.add(Object::Font)
}

#[win32_derive::dllexport]
pub fn SetBkMode(_ctx: &mut Context, _hdc: HDC, _mode: i32) -> i32 {
    1 // TRANSPARENT was the previous mode
}

#[win32_derive::dllexport]
pub fn SetTextColor(_ctx: &mut Context, _hdc: HDC, _color: COLORREF) -> u32 {
    0
}

fn text_extent(ctx: &mut Context, n: i32, size: u32) -> bool {
    // A nominal 8x16 font.
    ctx.memory.write::<i32>(size, n.max(0) * 8);
    ctx.memory.write::<i32>(size + 4, 16);
    true
}

#[win32_derive::dllexport]
pub fn GetTextExtentPoint32W(
    ctx: &mut Context,
    _hdc: HDC,
    _lpString: u32,
    c: i32,
    psizl: u32,
) -> bool {
    text_extent(ctx, c, psizl)
}

#[win32_derive::dllexport]
pub fn GetTextExtentPoint32A(
    ctx: &mut Context,
    _hdc: HDC,
    _lpString: u32,
    c: i32,
    psizl: u32,
) -> bool {
    text_extent(ctx, c, psizl)
}

#[win32_derive::dllexport]
pub fn PatBlt(
    _ctx: &mut Context,
    _hdc: HDC,
    _x: i32,
    _y: i32,
    _w: i32,
    _h: i32,
    _rop: u32,
) -> bool {
    true
}

// Text output: Window.dll draws its log window and dialogs with these. Those windows aren't shown
// (only the game's viewport is), so the text is dropped.
#[win32_derive::dllexport]
pub fn ExtTextOutA(
    _ctx: &mut Context,
    _hdc: HDC,
    _x: i32,
    _y: i32,
    _options: u32,
    _lprect: u32,
    _lpString: u32,
    _c: u32,
    _lpDx: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn TextOutW(_ctx: &mut Context, _hdc: HDC, _x: i32, _y: i32, _lpString: u32, _c: i32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn SetBkColor(_ctx: &mut Context, _hdc: HDC, _color: COLORREF) -> u32 {
    0xffffff // the default, white, was the previous color
}

const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_NOT_SUPPORTED: u32 = 0xc000_00bb;

/// D3DKMTCreateDCFromMemory: a memory DC over the caller's pixels, which Wine makes as a DIB
/// section on that memory. winapi's DIB sections own their bits, so it is refused after Wine's
/// argument checks (a known gap; Wine's opengl32 tests call it, no game seen does).
/// Wine: dlls/win32u/dib.c NtGdiDdDDICreateDCFromMemory
#[win32_derive::dllexport]
pub fn D3DKMTCreateDCFromMemory(ctx: &mut Context, desc: u32) -> u32 {
    // D3DKMT_CREATEDCFROMMEMORY: pMemory is its first field.
    if desc == 0 || ctx.memory.read::<u32>(desc) == 0 {
        return STATUS_INVALID_PARAMETER;
    }
    crate::faked::faked!(
        "gdi32",
        "D3DKMTCreateDCFromMemory refused (STATUS_NOT_SUPPORTED): no DIB sections over caller memory"
    );
    STATUS_NOT_SUPPORTED
}

/// D3DKMTDestroyDCFromMemory: nothing is ever made by D3DKMTCreateDCFromMemory, so every
/// handle pair is one Wine would refuse too (it checks hDc is a memory DC holding hBitmap).
/// Wine: dlls/win32u/dib.c NtGdiDdDDIDestroyDCFromMemory
#[win32_derive::dllexport]
pub fn D3DKMTDestroyDCFromMemory(_ctx: &mut Context, desc: u32) -> u32 {
    if desc != 0 {
        // Wine would delete a memory DC and bitmap made some other way; they stay.
        crate::faked::faked!(
            "gdi32",
            "D3DKMTDestroyDCFromMemory refused (STATUS_INVALID_PARAMETER): nothing deleted"
        );
    }
    STATUS_INVALID_PARAMETER
}
