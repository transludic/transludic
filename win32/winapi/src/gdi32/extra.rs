// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// CreateBitmapIndirect, CreateDIBitmap follow Wine's dlls/gdi32/objects.c, dlls/win32u/dib.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/gdi32/objects.c:
//   Copyright 1993 Alexandre Julliard
//   Copyright 2021 Jacek Caban for CodeWeavers
// Wine 12.0-rc1 dlls/win32u/dib.c:
//   Copyright 1993,1994  Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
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

// Wine: dlls/gdi32/objects.c CreateSolidBrush
#[win32_derive::dllexport(nolock)]
pub fn CreateSolidBrush(_ctx: &mut Context, color: COLORREF) -> HGDIOBJ {
    gdi32::lock().objects.add(Object::Brush(Brush(color)))
}

// Wine: dlls/win32u/brush.c NtGdiCreatePatternBrushInternal -> create_brush (BS_PATTERN): NULL
// for a handle that isn't a bitmap; else the bitmap's image is copied (gdi32::pattern_brush).
#[win32_derive::dllexport(nolock)]
pub fn CreatePatternBrush(ctx: &mut Context, hbm: HBITMAP) -> HGDIOBJ {
    gdi32::pattern_brush(ctx, hbm)
}

/// A w x h bitmap of 32-bit pixels on the process heap; NULL when its size overflows
/// (ERROR_INVALID_PARAMETER) or the heap can't hold it (ERROR_NOT_ENOUGH_MEMORY). Wine:
/// dlls/win32u/bitmap.c NtGdiCreateBitmap's stride * height overflow check and calloc failure
/// (issue 1005: w * h * 4 wrapped in 32 bits, a 4-byte block for a huge bitmap).
pub(crate) fn new_bitmap(ctx: &mut Context, w: u32, h: u32) -> HBITMAP {
    new_bitmap_of(ctx, w, h, 32)
}

/// A w x h device bitmap of `bpp` (1, 4, 8, 16, 24 or 32) bits a pixel, black. 32 bits: our
/// RGBA surface layout (as new_bitmap). Other depths keep Windows' layout, rows top-down
/// (Wine: NtGdiCreateBitmap keeps the requested depth, its bits get_dib_stride rows, which
/// GetBitmapBits hands out get_bitmap_stride wide; issue 1483). One of 1, 4 or 8 bits has
/// Wine's default colour table (palette.rs default_color_table); blits from a 1-bit one take
/// the destination DC's colours (ddb_bits.rs blit_source).
pub(crate) fn new_bitmap_of(ctx: &mut Context, w: u32, h: u32, bpp: u8) -> HBITMAP {
    // Wine: get_dib_stride, rows padded to 4 bytes.
    let stride = u64::from(w)
        .saturating_mul(u64::from(bpp))
        .saturating_add(31)
        >> 5;
    let size = stride
        .checked_mul(4)
        .and_then(|n| n.checked_mul(u64::from(h)))
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n < 0x8000_0000);
    let Some(size) = size else {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return HBITMAP::null();
    };
    let Some(pixels) = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, size.max(4))
    else {
        kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return HBITMAP::null();
    };
    // A new bitmap is black (Wine: dlls/win32u/bitmap.c NtGdiCreateBitmap callocs its bits):
    // the block may be a deleted bitmap's, picture and all.
    if !crate::guest::fill(
        &mut ctx.memory,
        pixels,
        usize::try_from(size.max(4)).unwrap_or(usize::MAX),
        0,
    ) {
        kernel32::lock().process_heap.free(&mut ctx.memory, pixels);
        kernel32::set_last_error(8);
        return HBITMAP::null();
    }
    // Device bitmaps keep Windows' layout at every depth, 32 bits included: B, G, R and an X
    // byte that blits between 32-bit bitmaps carry (gdi32 tests bitmap.c test_32bit_ddb,
    // 4080/4109: StretchBlt to a 32-bit DIB keeps CreateBitmap's 0x40, where an R, G, B, A
    // bitmap lost it). Only window surfaces are R, G, B, A (Bitmap::new_simple), their A kept opaque.
    let mut bitmap = Bitmap::new_simple(w, h, pixels);
    bitmap.bgrx = true;
    if bpp != 32 {
        bitmap.bit_count = bpp;
        bitmap.palette = super::palette::default_color_table(bpp);
    }
    let h = gdi32::lock().new_bitmap_handle(bitmap).0;
    gdi32::note_heap_pixels(h, pixels); // (freed by DeleteObject: issue 1007)
    h
}

/// Device bitmaps of the depth asked for (1, 4, 8, 16, 24 or 32 bits; 32 as B, G, R, X).
/// Initial bits are set as SetBitmapBits sets them (ddb_bits.rs). Wine: dlls/gdi32/objects.c
/// CreateBitmap and dlls/win32u/bitmap.c NtGdiCreateBitmap (issue 1483: every depth was made
/// 32-bit, so GetObject described 1-bit bitmaps as 32-bit and bitmap.c aborted).
#[win32_derive::dllexport(nolock)]
pub fn CreateBitmap(
    ctx: &mut Context,
    nWidth: i32,
    nHeight: i32,
    nPlanes: u32,
    nBitCount: u32,
    lpBits: u32,
) -> HBITMAP {
    // Wine: dlls/gdi32/objects.c CreateBitmap: a 0 width or height is the default 1x1 bitmap;
    // dlls/win32u/bitmap.c NtGdiCreateBitmap: past 0x7ffffff is ERROR_INVALID_PARAMETER, a
    // negative size is taken as its magnitude. (gdi32 tests bitmap.c test_bitmap.)
    if nWidth == 0 || nHeight == 0 {
        return gdi32::default_bitmap();
    }
    if nWidth > 0x7ff_ffff || nHeight > 0x7ff_ffff {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return HBITMAP::null();
    }
    // NtGdiCreateBitmap: one plane only; a depth Windows doesn't have rounds up to the next
    // of 1, 4, 8, 16, 24, 32, past 32 is ERROR_INVALID_PARAMETER.
    let bpp: u8 = match nBitCount {
        1 => 1,
        0..=4 => 4,
        5..=8 => 8,
        9..=16 => 16,
        17..=24 => 24,
        25..=32 => 32,
        _ => 0,
    };
    if nPlanes != 1 || bpp == 0 {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return HBITMAP::null();
    }
    let (w, h) = (nWidth.unsigned_abs(), nHeight.unsigned_abs());
    let hbm = new_bitmap_of(ctx, w, h, bpp);
    if lpBits != 0 && !hbm.is_null() {
        // NtGdiCreateBitmap: NtGdiSetBitmapBits(height * bmWidthBytes).
        let count = super::ddb_bits::bitmap_stride(w, bpp).saturating_mul(h);
        super::ddb_bits::set_bitmap_bits(
            ctx,
            hbm,
            i32::try_from(count).unwrap_or(i32::MAX),
            lpBits,
        );
    }
    hbm
}

/// CreateBitmapIndirect: creates a bitmap from a BITMAP struct; NULL pointer or non-zero bmType
/// fails with ERROR_INVALID_PARAMETER, and bmWidthBytes is ignored.
// Wine: dlls/gdi32/objects.c CreateBitmapIndirect
// provenance: wine-port dlls/gdi32/objects.c CreateBitmapIndirect (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn CreateBitmapIndirect(ctx: &mut Context, pbm: u32) -> HBITMAP {
    if pbm == 0 {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return HBITMAP::null();
    }
    // BITMAP: 24 bytes with bmBits at +20; 64-bit 32 bytes with it at +24.
    let (size, bits_at) = if ctx.cpu.long_mode() {
        (32, 24)
    } else {
        (24, 20)
    };
    let Some(bytes) = crate::guest::bytes(&ctx.memory, pbm, size) else {
        crate::guest::bad_pointer("CreateBitmapIndirect", pbm);
        kernel32::set_last_error(87);
        return HBITMAP::null();
    };
    let read_i32 = |off: usize| -> i32 {
        bytes
            .get(off..off.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, i32::from_le_bytes)
    };
    let read_u16 = |off: usize| -> u16 {
        bytes
            .get(off..off.saturating_add(2))
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map_or(0, u16::from_le_bytes)
    };
    let read_u32 = |off: usize| -> u32 {
        bytes
            .get(off..off.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let bm_type = read_i32(0);
    if bm_type != 0 {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return HBITMAP::null();
    }
    let width = read_i32(4);
    let height = read_i32(8);
    // bmWidthBytes at offset 12 is ignored by Windows and Wine.
    let planes = u32::from(read_u16(16));
    let bits_pixel = u32::from(read_u16(18));
    let bits = read_u32(bits_at);
    CreateBitmap(ctx, width, height, planes, bits_pixel, bits)
}

// provenance: wine-port dlls/gdi32/objects.c CreateDIBitmap (LGPL-2.1-or-later)
// provenance: wine-port dlls/win32u/dib.c NtGdiCreateDIBitmapInternal (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn CreateDIBitmap(
    ctx: &mut Context,
    hdc: HDC,
    pbmih: u32,
    flInit: u32,
    pjBits: u32,
    pbmi: u32,
    iUsage: u32,
) -> HBITMAP {
    // Wine: dlls/gdi32/objects.c CreateDIBitmap: no header, or a header of neither size, or a
    // JPEG/PNG one, is NULL; a 0 width or height is the default bitmap (the stock 1x1 one).
    // Then dlls/win32u/dib.c NtGdiCreateDIBitmapInternal: a usage past DIB_PAL_INDICES or a
    // negative width is NULL; NULL hdc or a monochrome memory DC yields a 1-bpp DDB, while every
    // colour DC (display DC even in 8-bpp mode, or memory DC holding any >1-bpp bitmap/DIB)
    // yields a 32-bpp DDB matching CreateCompatibleBitmap so SetDIBits/BitBlt/SelectObject work;
    // and CBM_INIT copies the pixels via set_di_bits, deleting the bitmap on failure.
    const CBM_INIT: u32 = 4;
    const BI_JPEG: u32 = 4;
    const BI_PNG: u32 = 5;
    let Some(header) = dib_header(&ctx.memory, pbmih) else {
        return HBITMAP::null();
    };
    if header.compression == BI_JPEG || header.compression == BI_PNG {
        return HBITMAP::null();
    }
    let (w, h) = (header.width, header.height);
    if w == 0 || h == 0 {
        return gdi32::default_bitmap();
    }
    if iUsage > DIB_PAL_INDICES || w < 0 {
        return HBITMAP::null();
    }
    let bpp: u8 = if hdc.is_null() {
        1
    } else {
        let is_dce = crate::user32::dce::is_dce(hdc);
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return HBITMAP::null();
        };
        if dc.display || dc.hwnd != 0 || is_dce || dc.bitmap().bit_count > 1 {
            32
        } else {
            1
        }
    };
    let abs_w = w.unsigned_abs();
    let abs_h = h.unsigned_abs();
    let hbm = new_bitmap_of(ctx, abs_w, abs_h, bpp);
    if hbm.is_null() {
        return HBITMAP::null();
    }
    if flInit & CBM_INIT != 0 {
        let lines = gdi32::SetDIBits(
            ctx,
            hdc,
            hbm,
            0,
            abs_h,
            Ptr::new(pjBits),
            Ptr::new(pbmi),
            iUsage,
        );
        if lines == 0 {
            gdi32::DeleteObject(ctx, hbm);
            return HBITMAP::null();
        }
    }
    hbm
}

/// A DIB the application draws into directly: its pixels live in guest memory and are
/// returned through ppvBits.
// Wine: include/wingdi.h declares it; only the internal allocation call changed here.
#[win32_derive::dllexport(nolock)]
pub fn CreateDIBSection(
    ctx: &mut Context,
    hdc: HDC,
    pbmi: Ptr<u8>,
    usage: u32,
    ppvBits: Ptr<u32>,
    _hSection: u32,
    _offset: u32,
) -> HBITMAP {
    // Wine: dlls/win32u/dib.c NtGdiCreateDIBSection: *bits is NULL until the section is made.
    if ppvBits.addr != 0 {
        crate::guest::write_ptr(ctx, ppvBits.addr, 0);
    }
    // bitmapinfo_from_user_bitmapinfo (no compression), then the usage and planes checks.
    let Some(info) = dib_header(&ctx.memory, pbmi.addr) else {
        return HBITMAP::null();
    };
    if usage > DIB_PAL_INDICES
        || !info.valid_format(false)
        || (usage == DIB_PAL_INDICES && (info.bit_count != 1 || info.compression != BI_RGB))
        || usage > DIB_PAL_COLORS
        || (info.planes != 1
            && u32::from(info.planes).saturating_mul(u32::from(info.bit_count)) > 16)
    {
        return HBITMAP::null();
    }
    if info.compression == BI_BITFIELDS {
        // (The masks are at bmiColors, offset 40, whatever the header's size: Wine's
        // bitmapinfo_from_user_bitmapinfo reads a V4/V5 header's masks from there too
        // (dlls/win32u/dib.c). None may be 0, nor are palette colors allowed.)
        let masks: [u32; 3] = ctx.memory.read(pbmi.addr.wrapping_add(40));
        if usage == DIB_PAL_COLORS || masks.contains(&0) {
            return HBITMAP::null();
        }
    }
    let Some((mut bitmap, _)) = ctx
        .memory
        .bytes
        .get(pbmi.addr as usize..)
        .and_then(Bitmap::parse)
    else {
        return HBITMAP::null();
    };
    if usage == DIB_PAL_COLORS && info.bit_count <= 8 {
        let Some(table) = pal_colors_table(ctx, hdc, pbmi.addr, &info) else {
            return HBITMAP::null();
        };
        bitmap.palette = table;
    }
    let Some((hbm, pixels)) = new_dib_section(ctx, bitmap) else {
        return HBITMAP::null();
    };
    if ppvBits.addr != 0 {
        crate::guest::write_ptr(ctx, ppvBits.addr, pixels.into());
    }
    hbm
}

/// Give `bitmap`, a DIB section not yet made, its zeroed bits and its handle; the answer is
/// the handle and where the bits are. None when its size is too big or the memory isn't there.
pub(super) fn new_dib_section(ctx: &mut Context, mut bitmap: Bitmap) -> Option<(HBITMAP, u32)> {
    // The bits: zeroed, or NULL when they can't be had (Wine: dib.c NtGdiCreateDIBSection's
    // "goto error" when the section or memory isn't there). Sizes are reckoned in 64 bits, so a
    // huge width or height is refused rather than wrapping.
    let size = u64::from(bitmap.width)
        .checked_mul(u64::from(bitmap.bit_count))
        .and_then(|bits| bits.checked_add(31))
        .map(|bits| (bits >> 5) << 2)
        .and_then(|stride| stride.checked_mul(u64::from(bitmap.height)))
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n < 0x8000_0000)?;
    // NtAllocateVirtualMemory(MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE): the bits are a
    // region of their own, page-aligned.
    const MEM_COMMIT_RESERVE: u32 = 0x3000;
    const PAGE_READWRITE: u32 = 4;
    // (virtual_alloc_ex: VirtualAlloc itself reads a 64-bit program's size from this call's own
    // arguments.)
    let pixels = kernel32::virtual_alloc_ex(
        ctx,
        Ptr::new(0),
        size.max(4),
        MEM_COMMIT_RESERVE,
        PAGE_READWRITE,
        false,
    );
    if pixels == 0 {
        return None;
    }
    if let Some(bits) = ctx
        .memory
        .bytes
        .get_mut(pixels as usize..(pixels as usize).saturating_add(size as usize))
    {
        bits.fill(0);
    }
    bitmap.pixels = pixels;
    bitmap.dib = true;
    log::info!("DIB section: {bitmap:?}");
    Some((gdi32::lock().new_bitmap_handle(bitmap).0, pixels))
}

/// A DIB_PAL_COLORS colour table: each of the header's WORD indices (biClrUsed of them, 0
/// meaning all, at most 1 << biBitCount) is the colour of that entry of `hdc`'s selected
/// palette (modulo the entries read), the rest of the 1 << biBitCount entries black. None (the
/// DIB isn't made) for a DC without a palette or a palette without entries. Wine:
/// dlls/win32u/dib.c bitmapinfo_from_user_bitmapinfo (the count), fill_color_table_from_pal_colors.
pub(super) fn pal_colors_table(
    ctx: &mut Context,
    hdc: HDC,
    pbmi: u32,
    info: &DibHeader,
) -> Option<Box<[gdi32::COLORREF]>> {
    const OBJ_PAL: u32 = 5;
    let max = 1usize.checked_shl(u32::from(info.bit_count))?;
    let clr_used = if info.header_size >= 40 {
        ctx.memory.read::<u32>(pbmi.wrapping_add(32)) as usize
    } else {
        0
    };
    let colors = if clr_used == 0 {
        max
    } else {
        clr_used.min(max)
    };
    let hpal = gdi32::GetCurrentObject(ctx, hdc, OBJ_PAL);
    let entries = match gdi32::lock().objects.get(hpal) {
        Some(gdi32::Object::Palette(e)) => e.iter().take(colors).copied().collect::<Vec<u32>>(),
        _ => return None,
    };
    if entries.is_empty() {
        return None;
    }
    let indices = crate::guest::bytes(
        &ctx.memory,
        pbmi.wrapping_add(info.header_size),
        colors.checked_mul(2)?,
    )?;
    let mut table = vec![gdi32::COLORREF::default(); max];
    for (k, t) in table.iter_mut().take(colors).enumerate() {
        let at = |n: usize| {
            k.checked_mul(2)
                .and_then(|o| o.checked_add(n))
                .and_then(|o| indices.get(o))
                .copied()
                .unwrap_or(0)
        };
        let i = usize::from(u16::from_le_bytes([at(0), at(1)]));
        let e = entries
            .get(i.checked_rem(entries.len()).unwrap_or(0))
            .copied()
            .unwrap_or(0);
        *t = gdi32::COLORREF::from_rgb(e as u8, (e >> 8) as u8, (e >> 16) as u8);
    }
    Some(table.into_boxed_slice())
}

/// Whether a ternary raster operation reads the source. Wine: dlls/win32u/bitblt.c
/// rop_uses_src.
pub(crate) fn rop_uses_src(rop: u32) -> bool {
    rop.wrapping_shr(2) & 0x33_0000 != rop & 0x33_0000
}

/// PatBlt. Wine: dlls/win32u/bitblt.c NtGdiPatBlt (a rop that reads the source is FALSE, an
/// unknown DC FALSE; the corners go through the mapping mode, lp_to_dp) and dlls/win32u/dibdrv/
/// graphics.c dibdrv_PatBlt: the ternary rop is the binary one it is without the source
/// (get_rop2_from_rop), and the rectangle is filled with the DC's brush under it, clipped to
/// the bitmap (fill.rs; hatched and pattern brushes faked there). The rectangle is Wine's
/// get_bounding_rect of the device corners (dlls/win32u/ntgdi_private.h; get_vis_rectangles
/// in bitblt.c): a negative device extent (a negative width or height, a mirrored mapping)
/// covers x + w + 1 ..= x, so the corner the extent starts from is in it (issue 2076).
#[win32_derive::dllexport(nolock)]
pub fn PatBlt(ctx: &mut Context, hdc: HDC, x: i32, y: i32, w: i32, h: i32, rop: u32) -> bool {
    if rop_uses_src(rop) {
        return false;
    }
    let Some((p0, p1)) = gdi32::lock().dcs.get(hdc).map(|dc| {
        (
            dc.mapping.lp_to_dp(crate::POINT { x, y }),
            dc.mapping.lp_to_dp(crate::POINT {
                x: x.saturating_add(w),
                y: y.saturating_add(h),
            }),
        )
    }) else {
        return false;
    };
    let rop2 = gdi32::fill::rop2_from_rop3(rop);
    let (x0, x1) = bounding(p0.x, p1.x);
    let (y0, y1) = bounding(p0.y, p1.y);
    gdi32::fill::pat_blt(&mut ctx.memory, hdc, (x0, y0, x1, y1), rop2);
    true
}

/// One axis of Wine's get_bounding_rect (dlls/win32u/ntgdi_private.h) from the device corners
/// `a` (where the extent starts) and `b` (start + extent): `a..b`, or for a negative extent
/// `b + 1..a + 1`.
fn bounding(a: i32, b: i32) -> (i32, i32) {
    if a > b {
        (b.saturating_add(1), a.saturating_add(1))
    } else {
        (a, b)
    }
}

const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_NOT_SUPPORTED: u32 = 0xc000_00bb;

/// D3DKMTCreateDCFromMemory: a memory DC over the caller's pixels, which Wine makes as a DIB
/// section on that memory. winapi's DIB sections own their bits, so it is refused after Wine's
/// argument checks (a known gap; Wine's opengl32 tests call it, no game seen does).
/// Wine: dlls/win32u/dib.c NtGdiDdDDICreateDCFromMemory
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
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

const BI_RGB: u32 = 0;
const BI_RLE8: u32 = 1;
const BI_RLE4: u32 = 2;
const BI_BITFIELDS: u32 = 3;
const DIB_PAL_COLORS: u32 = 1;
const DIB_PAL_INDICES: u32 = 2;

/// A BITMAPINFOHEADER's fields, from it or a BITMAPCOREHEADER (Wine: dlls/win32u/dib.c
/// bitmapinfoheader_from_user_bitmapinfo).
#[derive(Debug, Clone, Copy)]
pub(crate) struct DibHeader {
    pub header_size: u32,
    pub width: i32,
    pub height: i32,
    pub planes: u16,
    pub bit_count: u16,
    pub compression: u32,
    pub size_image: u32,
}

/// The header at `addr`: None for a null pointer or a size that is neither a BITMAPCOREHEADER's
/// (12) nor at least a BITMAPINFOHEADER's (40).
pub(crate) fn dib_header(mem: &runtime::Memory, addr: u32) -> Option<DibHeader> {
    if addr == 0 {
        return None;
    }
    let size: u32 = mem.read(addr);
    if size == 12 {
        let [w, h, planes, bpp]: [u16; 4] = mem.read(addr.wrapping_add(4));
        return Some(DibHeader {
            header_size: 12,
            width: i32::from(w),
            height: i32::from(h),
            planes,
            bit_count: bpp,
            compression: BI_RGB,
            size_image: 0,
        });
    }
    if size < 40 {
        return None;
    }
    let [w, h]: [i32; 2] = mem.read(addr.wrapping_add(4));
    let [planes, bpp]: [u16; 2] = mem.read(addr.wrapping_add(12));
    let [compression, size_image]: [u32; 2] = mem.read(addr.wrapping_add(16));
    Some(DibHeader {
        header_size: size,
        width: w,
        height: h,
        planes,
        bit_count: bpp,
        compression,
        size_image,
    })
}

impl DibHeader {
    /// Wine: dlls/win32u/dib.c is_valid_dib_format.
    pub(crate) fn valid_format(&self, allow_compression: bool) -> bool {
        if self.width <= 0 || self.height == 0 {
            return false;
        }
        if allow_compression && (self.compression == BI_RLE4 || self.compression == BI_RLE8) {
            if self.height < 0 || self.size_image == 0 {
                return false;
            }
            return u32::from(self.bit_count) == if self.compression == BI_RLE4 { 4 } else { 8 };
        }
        if self.planes == 0 || self.bit_count == 0 {
            return false;
        }
        // (The size overflow checks: stride * |height| fits 32 bits.)
        let image = u64::from(self.width.unsigned_abs())
            .checked_mul(u64::from(self.bit_count))
            .and_then(|bits| bits.checked_add(31))
            .map(|bits| (bits >> 5) << 2)
            .filter(|&stride| stride <= u64::from(u32::MAX))
            .and_then(|stride| stride.checked_mul(u64::from(self.height.unsigned_abs())));
        if !image.is_some_and(|n| n <= u64::from(u32::MAX)) {
            return false;
        }
        match self.bit_count {
            1 | 4 | 8 | 24 => self.compression == BI_RGB,
            16 | 32 => self.compression == BI_BITFIELDS || self.compression == BI_RGB,
            _ => false,
        }
    }
}

#[cfg(test)]
mod dib_tests {
    use super::*;

    /// A BITMAPINFOHEADER for a 2x2 DIB at `at`, its colours (or masks) 0xaa, as Wine's
    /// test_dib_formats builds it.
    fn header(ctx: &mut Context, at: u32, planes: u16, bpp: u16, compr: u32) {
        ctx.memory.write::<[u32; 3]>(at, [40, 2, 2]);
        ctx.memory.write::<[u16; 2]>(at + 12, [planes, bpp]);
        ctx.memory
            .write::<[u32; 6]>(at + 16, [compr, 0, 0, 0, 0, 0]);
        crate::guest::write_bytes(&mut ctx.memory, at + 40, &[0xaa; 1024]);
    }

    /// Wine's dlls/gdi32/tests/bitmap.c test_createdibitmap: no header is NULL, with CBM_INIT
    /// or without; and test_dib_formats's CreateDIBitmap of a JPEG or PNG header (NULL), of
    /// any other (a bitmap: "no sanity checks in CreateDIBitmap except compression").
    #[test]
    fn create_dib_bitmap_checks() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::create_dib_bitmap_checks"),
            || {
                let mut ctx = crate::test_util::context_of(0x4_0000);
                let ctx = &mut ctx;
                crate::kernel32::init_state(0, 0..0);
                crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x2_0000);
                assert!(CreateDIBitmap(ctx, HDC::null(), 0, 4, 0, 0, 0).is_null());
                assert!(CreateDIBitmap(ctx, HDC::null(), 0, 0, 0, 0, 0).is_null());
                // A 0 size: the stock default bitmap (objects.c CreateDIBitmap's
                // GetStockObject(STOCK_LAST + 1)), the same each time, kept by DeleteObject.
                let bi0 = 0x1_4000;
                header(ctx, bi0, 1, 32, BI_RGB);
                ctx.memory.write::<u32>(bi0 + 4, 0);
                let a = CreateDIBitmap(ctx, HDC::null(), bi0, 0, 0, 0, 0);
                assert!(!a.is_null());
                assert_eq!(CreateDIBitmap(ctx, HDC::null(), bi0, 0, 0, 0, 0), a);
                assert!(gdi32::DeleteObject(ctx, a));
                assert_eq!(gdi32::GetObjectType(ctx, a), 7); // OBJ_BITMAP, still
                let bi = 0x1_0000;
                for compr in 0..8u32 {
                    header(ctx, bi, 1, 7, compr);
                    let h = CreateDIBitmap(ctx, HDC::null(), bi, 0, 0x1_8000, bi, 0);
                    assert_eq!(h.is_null(), compr == 4 || compr == 5, "{compr}");
                }
            },
        );
    }

    /// Wine's dlls/gdi32/tests/gdiobj.c test_gdi_objects (DeleteObject(NULL): FALSE, the last
    /// error untouched) and NtGdiDeleteObjectApp's rules: a stock object stays (TRUE), a
    /// deleted object is gone (GetObjectType 0, a second DeleteObject FALSE), one selected into
    /// a DC is TRUE (its deletion deferred), a DC handle deletes the DC.
    #[test]
    fn delete_object_rules() {
        crate::test_util::in_own_process(concat!(module_path!(), "::delete_object_rules"), || {
            use crate::gdi32::{GetObjectType, GetStockObject, GetStockObjectArg, SelectObject};
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            kernel32::mappings().set_limit(4 << 20);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x4_0000, 0x4_0000);
            crate::kernel32::set_last_error(0);
            assert!(!gdi32::DeleteObject(ctx, HGDIOBJ::null()));
            assert_eq!(crate::kernel32::GetLastError(ctx), 0);

            let stock = GetStockObject(ctx, Ok(GetStockObjectArg::BLACK_PEN));
            assert!(gdi32::DeleteObject(ctx, stock));
            assert_eq!(GetObjectType(ctx, stock), 1, "OBJ_PEN, still");

            let brush = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(1, 2, 3));
            assert_eq!(GetObjectType(ctx, brush), 2); // OBJ_BRUSH
            assert!(gdi32::DeleteObject(ctx, brush));
            assert_eq!(GetObjectType(ctx, brush), 0);
            assert!(!gdi32::DeleteObject(ctx, brush));

            let bi = 0x1_0000;
            header(ctx, bi, 1, 32, BI_RGB);
            let dib = CreateDIBSection(ctx, HDC::null(), Ptr::new(bi), 0, Ptr::new(0x1_1000), 0, 0);
            assert!(!dib.is_null());
            let mem = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let old = SelectObject(ctx, mem, dib);
            assert!(
                gdi32::DeleteObject(ctx, dib),
                "selected: deletion deferred, TRUE"
            );
            // Deselected, it goes; deleting it again fails (Wine 12, probe
            // tools/wineprobe/gdi32_delete_selected.c: "bitmap type after deselect 0").
            SelectObject(ctx, mem, old);
            assert_eq!(GetObjectType(ctx, dib), 0);
            assert!(!gdi32::DeleteObject(ctx, dib));
            assert!(gdi32::DeleteObject(ctx, mem), "a DC: deleted");
            assert_eq!(GetObjectType(ctx, mem), 0);
        });
    }

    /// Wine's dlls/gdi32/tests/bitmap.c test_dibsections color table checks: GetDIBColorTable of
    /// a 1-bit DIB section selected into a DC gives its 2 colors as made (RGBQUADs); asked from
    /// past the table, 0; SetDIBColorTable changes the entries it has, their count, and
    /// GetDIBColorTable reads them back; a bitmap without a table (32-bit) has none.
    #[test]
    fn dib_color_table() {
        crate::test_util::in_own_process(concat!(module_path!(), "::dib_color_table"), || {
            use crate::gdi32::{GetDIBColorTable, SelectObject, SetDIBColorTable};
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            kernel32::mappings().set_limit(4 << 20);
            let (bi, out) = (0x1_0000u32, 0x1_2000u32);
            header(ctx, bi, 1, 1, BI_RGB);
            ctx.memory
                .write::<[u32; 2]>(bi + 40, [0x00ff_0000, 0x0000_ff00]);
            let dib = CreateDIBSection(ctx, HDC::null(), Ptr::new(bi), 0, Ptr::new(0), 0, 0);
            assert!(!dib.is_null());
            let mem = gdi32::CreateCompatibleDC(ctx, HDC::null());
            SelectObject(ctx, mem, dib);
            assert_eq!(GetDIBColorTable(ctx, mem, 0, 256, out), 2);
            assert_eq!(ctx.memory.read::<[u32; 2]>(out), [0x00ff_0000, 0x0000_ff00]);
            assert_eq!(GetDIBColorTable(ctx, mem, 2, 1, out), 0);
            ctx.memory.write::<u32>(out, 0x0012_3456);
            assert_eq!(SetDIBColorTable(ctx, mem, 1, 5, out), 1);
            assert_eq!(GetDIBColorTable(ctx, mem, 1, 1, out + 8), 1);
            assert_eq!(ctx.memory.read::<u32>(out + 8), 0x0012_3456);

            header(ctx, bi, 1, 32, BI_RGB);
            let dib32 = CreateDIBSection(ctx, HDC::null(), Ptr::new(bi), 0, Ptr::new(0), 0, 0);
            SelectObject(ctx, mem, dib32);
            assert_eq!(GetDIBColorTable(ctx, mem, 0, 256, out), 0);
            assert_eq!(GetDIBColorTable(ctx, HDC::from_raw(0x7777), 0, 1, out), 0);
        });
    }

    /// Wine's dlls/gdi32/tests/bitmap.c test_dib_formats (its CreateDIBSection checks, over a
    /// sample of its bpp/planes range: every compression and usage): a section is made only
    /// for a valid format (1/4/8/24 bpp BI_RGB, 16/32 bpp BI_RGB or BI_BITFIELDS), with planes
    /// 1 or planes * bpp <= 16, and not BI_BITFIELDS with DIB_PAL_COLORS; and test_dibsections'
    /// NULL BITMAPINFO (NULL, *bits NULL) and compressed section (refused). A section's bits
    /// are a page-aligned region of their own (NtAllocateVirtualMemory).
    #[test]
    fn create_dib_section_formats() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::create_dib_section_formats"),
            || {
                let mut ctx = crate::test_util::context_of(64 << 20);
                let ctx = &mut ctx;
                kernel32::mappings().set_limit(64 << 20);
                let (bi, pbits) = (0x1_0000u32, 0x2_0000u32);
                // test_dib_formats passes GetDC(0): a DC with the default palette, which
                // DIB_PAL_COLORS needs (a NULL DC has none: no section).
                let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
                for bpp in [0u16, 1, 2, 4, 8, 15, 16, 24, 32, 33, 64] {
                    for planes in [0u16, 1, 2, 4, 16, 64] {
                        for compr in 0..8u32 {
                            for format in 0..=1u32 {
                                let mut expect_ok = match bpp {
                                    1 | 4 | 8 | 24 => compr == BI_RGB,
                                    16 | 32 => compr == BI_RGB || compr == BI_BITFIELDS,
                                    _ => false,
                                };
                                if planes == 0 {
                                    expect_ok = false;
                                }
                                let want = expect_ok
                                    && (planes == 1 || u32::from(planes) * u32::from(bpp) <= 16)
                                    && (compr != BI_BITFIELDS || format != DIB_PAL_COLORS);
                                header(ctx, bi, planes, bpp, compr);
                                ctx.memory.write::<u32>(pbits, 0xdead_beef);
                                let h = CreateDIBSection(
                                    ctx,
                                    hdc,
                                    Ptr::new(bi),
                                    format,
                                    Ptr::new(pbits),
                                    0,
                                    0,
                                );
                                let bits = ctx.memory.read::<u32>(pbits);
                                assert_eq!(!h.is_null(), want, "{bpp}/{planes}/{compr}/{format}");
                                if want {
                                    assert!(bits != 0 && bits & 0xfff == 0, "bits {bits:#x}");
                                } else {
                                    assert_eq!(bits, 0, "{bpp}/{planes}/{compr}/{format}");
                                }
                            }
                        }
                    }
                }
                // A BITMAPV5HEADER (124 bytes) with BI_BITFIELDS: its masks are at offset 40
                // (dlls/win32u/dib.c bitmapinfo_from_user_bitmapinfo), and it is made.
                header(ctx, bi, 1, 32, BI_BITFIELDS);
                ctx.memory.write::<u32>(bi, 124);
                ctx.memory
                    .write::<[u32; 3]>(bi + 40, [0xff_0000, 0xff00, 0xff]);
                crate::guest::write_bytes(&mut ctx.memory, bi + 52, &[0; 72]);
                assert!(
                    !CreateDIBSection(ctx, HDC::null(), Ptr::new(bi), 0, Ptr::new(pbits), 0, 0)
                        .is_null()
                );

                // A NULL BITMAPINFO: NULL, and *bits NULL.
                ctx.memory.write::<u32>(pbits, 0xdead_beef);
                let h = CreateDIBSection(ctx, HDC::null(), Ptr::new(0), 0, Ptr::new(pbits), 0, 0);
                assert!(h.is_null());
                assert_eq!(ctx.memory.read::<u32>(pbits), 0);
                // A compressed section: refused.
                header(ctx, bi, 1, 8, BI_RLE8);
                ctx.memory.write::<u32>(bi + 20, 100); // biSizeImage
                assert!(
                    CreateDIBSection(ctx, HDC::null(), Ptr::new(bi), 0, Ptr::new(pbits), 0, 0)
                        .is_null()
                );
            },
        );
    }
}

#[cfg(test)]
#[path = "create_bitmap_tests.rs"]
mod create_bitmap_tests;
