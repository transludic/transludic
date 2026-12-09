//! gdi32 functions Unreal's Window.dll and WinDrv.dll use: object creation for their
//! windows (brushes, bitmaps, fonts) and the DIB section SoftDrv renders into.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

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
    let Some((mut bitmap, _)) = ctx
        .memory
        .bytes
        .get(pbmi.addr as usize..)
        .and_then(Bitmap::parse)
    else {
        return HBITMAP::null();
    };
    // The bits: zeroed, or NULL when they can't be had (Wine: dib.c NtGdiCreateDIBSection's
    // "goto error" when the section or memory isn't there). Sizes are reckoned in 64 bits, so a
    // huge width or height is refused rather than wrapping.
    let size = u64::from(bitmap.width)
        .checked_mul(u64::from(bitmap.bit_count))
        .and_then(|bits| bits.checked_add(31))
        .map(|bits| (bits >> 5) << 2)
        .and_then(|stride| stride.checked_mul(u64::from(bitmap.height)))
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n < 0x8000_0000);
    let Some(size) = size else {
        return HBITMAP::null();
    };
    let Some(pixels) = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, size.max(4))
    else {
        return HBITMAP::null();
    };
    if let Some(bits) = ctx
        .memory
        .bytes
        .get_mut(pixels as usize..(pixels as usize).saturating_add(size as usize))
    {
        bits.fill(0);
    }
    bitmap.pixels = pixels;
    bitmap.dib = true;
    log::info!("CreateDIBSection: {bitmap:?}");
    if ppvBits.addr != 0 {
        ctx.memory.write::<u32>(ppvBits.addr, pixels);
    }
    gdi32::lock().new_bitmap_handle(bitmap).0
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
