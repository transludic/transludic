// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// is_dib_monochrome follows Wine's dlls/user32/cursoricon.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/user32/cursoricon.c:
//   Copyright 1995 Alexandre Julliard
//   Copyright 1996 Martin Von Loewis
//   Copyright 1997 Alex Korobka
//   Copyright 1998 Turchanov Sergey
//   Copyright 2007 Henri Verbeet
//   Copyright 2009 Vincent Povirk for CodeWeavers
//   Copyright 2016 Dmitry Timoshkov
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::*;

use super::*;
use crate::{Ptr, gdi32, handle::HANDLE, kernel32};

fn standin_name(ctx: &Context, addr: u32, wide: bool) -> Option<super::cursoricon::StandInName> {
    let parsed = if wide {
        parse_resource_name_w(ctx, addr)?
    } else {
        parse_resource_name_a(ctx, addr)?
    };
    Some(match parsed {
        ResName::Id(id) => super::cursoricon::StandInName::Id(id),
        ResName::Name(w) => super::cursoricon::StandInName::Name(w),
    })
}

// Wine: dlls/user32/cursoricon.c LoadCursorA
#[win32_derive::dllexport(nolock)]
pub fn LoadCursorA(ctx: &mut Context, hInstance: HINSTANCE, lpCursorName: Ptr<u8>) -> HCURSOR {
    // Cursors and icons aren't drawn; a stable non-null handle per (module, type, name, size)
    // is enough, and we record its resource origin so CopyImage can resolve the PE resource.
    super::cursoricon::intern_standin(
        hInstance,
        standin_name(ctx, lpCursorName.addr, false),
        false,
        0,
        0,
        lpCursorName.addr,
    )
}

// Wine: dlls/user32/cursoricon.c LoadIconA
#[win32_derive::dllexport(nolock)]
pub fn LoadIconA(ctx: &mut Context, hInstance: HINSTANCE, lpIconName: Ptr<u8>) -> HICON {
    // Cursors and icons aren't drawn; a stable non-null handle per (module, type, name, size)
    // is enough, and we record its resource origin so CopyImage can resolve the PE resource.
    super::cursoricon::intern_standin(
        hInstance,
        standin_name(ctx, lpIconName.addr, false),
        true,
        0,
        0,
        lpIconName.addr,
    )
}

const IMAGE_BITMAP: u32 = 0;
const IMAGE_ICON: u32 = 1;
const IMAGE_CURSOR: u32 = 2;
const LR_LOADFROMFILE: u32 = 0x10;
const LR_LOADTRANSPARENT: u32 = 0x20;
const LR_LOADMAP3DCOLORS: u32 = 0x1000;
const LR_CREATEDIBSECTION: u32 = 0x2000;
const ERROR_RESOURCE_NAME_NOT_FOUND: u32 = 1814;

fn is_intresource(x: u32) -> bool {
    x >> 16 == 0
}

fn parse_resource_name_a(ctx: &Context, addr: u32) -> Option<ResName> {
    if is_intresource(addr) {
        return Some(ResName::Id(addr));
    }
    let s = super::guestmem::str_a(&ctx.memory, addr)?;
    if let Some(rest) = s.strip_prefix('#')
        && let Ok(id) = rest.parse::<u16>()
    {
        return Some(ResName::Id(u32::from(id)));
    }
    Some(ResName::Name(widestring::U16String::from_str(&s)))
}

fn parse_resource_name_w(ctx: &Context, addr: u32) -> Option<ResName> {
    if is_intresource(addr) {
        return Some(ResName::Id(addr));
    }
    let s = super::guestmem::str_w(&ctx.memory, addr)?;
    if let Some(rest) = s.strip_prefix('#')
        && let Ok(id) = rest.parse::<u16>()
    {
        return Some(ResName::Id(u32::from(id)));
    }
    Some(ResName::Name(widestring::U16String::from_str(&s)))
}

enum ResName {
    Id(u32),
    Name(widestring::U16String),
}

impl ResName {
    fn as_ref(&self) -> exe::ResourceName<'_> {
        match self {
            ResName::Id(id) => exe::ResourceName::Id(*id),
            ResName::Name(w) => exe::ResourceName::Name(w),
        }
    }
}

/// LoadImageA: a bitmap resource as a GDI bitmap (as LoadBitmapA, from any of the program's
/// modules), an icon or cursor as LoadIconA/LoadCursorA's handle (they aren't drawn), and 0 for
/// any other type, as Wine's.
// Wine: dlls/user32/cursoricon.c LoadImageA, LoadImageW (IMAGE_BITMAP -> BITMAP_Load,
// IMAGE_ICON/IMAGE_CURSOR -> CURSORICON_Load, others 0)
#[win32_derive::dllexport(nolock)]
pub fn LoadImageA(
    ctx: &mut Context,
    hInst: HINSTANCE,
    name: Ptr<u8>,
    typ: u32,
    cx: u32,
    cy: u32,
    fuLoad: u32,
) -> HANDLE {
    load_image(ctx, hInst, name.addr, typ, cx, cy, fuLoad, false)
}

/// Wine: dlls/user32/cursoricon.c LoadImageW.
#[win32_derive::dllexport]
pub fn LoadImageW(
    ctx: &mut Context,
    hInst: HINSTANCE,
    name: Ptr<u16>,
    typ: u32,
    cx: u32,
    cy: u32,
    fuLoad: u32,
) -> HANDLE {
    load_image(ctx, hInst, name.addr, typ, cx, cy, fuLoad, true)
}

fn load_image(
    ctx: &mut Context,
    hInst: HINSTANCE,
    name_addr: u32,
    typ: u32,
    cx: u32,
    cy: u32,
    fuLoad: u32,
    wide: bool,
) -> HANDLE {
    if fuLoad & LR_LOADFROMFILE != 0 {
        if typ == IMAGE_BITMAP {
            // (An integer "name" has no file; Wine's map_fileW fails on it.)
            let Some(file) = (!is_intresource(name_addr))
                .then(|| super::guest_text(ctx, name_addr, !wide))
                .flatten()
            else {
                return HANDLE::null();
            };
            if cx != 0 || cy != 0 {
                crate::faked::faked!(
                    "user32",
                    "LoadImage(IMAGE_BITMAP, LR_LOADFROMFILE): cx/cy ignored (the bitmap isn't stretched)"
                );
            }
            if fuLoad & (LR_LOADTRANSPARENT | LR_LOADMAP3DCOLORS) != 0 {
                crate::faked::faked!(
                    "user32",
                    "LoadImage(IMAGE_BITMAP, LR_LOADFROMFILE): LR_LOADTRANSPARENT/LR_LOADMAP3DCOLORS ignored (the color table isn't remapped)"
                );
            }
            return bitmap_from_file(
                ctx,
                &String::from_utf16_lossy(&file),
                fuLoad & LR_CREATEDIBSECTION != 0,
            );
        }
        crate::faked::faked!(
            "user32",
            "LoadImage(IMAGE_ICON/CURSOR, LR_LOADFROMFILE) refused: 0"
        );
        return HANDLE::null();
    }
    match typ {
        IMAGE_ICON | IMAGE_CURSOR => {
            // CURSORICON_Load's icon: no cursor or icon is drawn, so a stable non-null handle
            // per (module, type, name, size), with its resource origin recorded.
            crate::faked::faked!("user32", "LoadImage(IMAGE_ICON/CURSOR): an undrawn handle");
            let h = super::cursoricon::intern_standin(
                hInst,
                standin_name(ctx, name_addr, wide),
                typ == IMAGE_ICON,
                cx as i32,
                cy as i32,
                name_addr,
            );
            return HANDLE::from_raw(h);
        }
        IMAGE_BITMAP => {}
        _ => return HANDLE::null(),
    }
    let res_name = if wide {
        parse_resource_name_w(ctx, name_addr)
    } else {
        parse_resource_name_a(ctx, name_addr)
    };
    let Some(res_name) = res_name else {
        crate::guest::bad_pointer("LoadImage", name_addr);
        return HANDLE::null();
    };
    let found = kernel32::lock().find_resource_in(
        ctx,
        hInst,
        exe::ResourceName::Id(exe::RT::BITMAP as u32),
        res_name.as_ref(),
    );
    let Some(buf) = found else {
        log::warn!("LoadImage({hInst:#x}, {name_addr:#x}): not found");
        kernel32::set_last_error(ERROR_RESOURCE_NAME_NOT_FOUND);
        return HANDLE::null();
    };
    // A resource that isn't a DIB Wine would take: NULL (Wine: user32 cursoricon.c
    // BITMAP_Load, bitmap_info_size failing).
    let Some((bitmap, pixels)) = gdi32::Bitmap::parse(buf) else {
        log::warn!("LoadImage({hInst:#x}, {name_addr:#x}): not a bitmap we can read");
        return HANDLE::null();
    };
    if (cx != 0 && cx != bitmap.width) || (cy != 0 && cy != bitmap.height) {
        // BITMAP_Load stretches to the asked size; this one stays as the resource has it.
        crate::faked::faked!("user32", "LoadImage: bitmap not stretched to cx/cy");
    }
    let pixels = pixels.to_vec();
    create_loaded_bitmap(ctx, bitmap, &pixels, fuLoad & LR_CREATEDIBSECTION != 0)
}

/// Wine: dlls/user32/cursoricon.c is_dib_monochrome: 1-bpp with [black, white] colour table.
// provenance: wine-port dlls/user32/cursoricon.c is_dib_monochrome (LGPL-2.1-or-later)
fn is_dib_monochrome(bitmap: &gdi32::Bitmap) -> bool {
    bitmap.bit_count == 1
        && bitmap.palette.len() >= 2
        && bitmap.palette.first().map(|c| c.to_rgb()) == Some([0, 0, 0])
        && bitmap.palette.get(1).map(|c| c.to_rgb()) == Some([0xff, 0xff, 0xff])
}

/// Creates a GDI bitmap from a parsed DIB and its pixel bytes, matching Wine's BITMAP_Load:
/// - `LR_CREATEDIBSECTION`: a real DIB section in the source's format with page-aligned bits;
/// - monochrome 1-bpp ([black, white] table): a 1-bpp DDB;
/// - any other colour depth (4, 8, 16, 24, 32 bpp or non-BW 1-bpp): a 32-bpp display-compatible
///   DDB so SelectObject accepts it on 32-bpp and 8-bpp displays.
// Wine: dlls/user32/cursoricon.c BITMAP_Load
fn create_loaded_bitmap(
    ctx: &mut Context,
    mut bitmap: gdi32::Bitmap,
    pixels: &[u8],
    dib_section: bool,
) -> HANDLE {
    if dib_section {
        const MEM_COMMIT_RESERVE: u32 = 0x3000;
        const PAGE_READWRITE: u32 = 4;
        let alloc_len = bitmap.pixels_len().max(pixels.len()).max(4);
        let Ok(alloc_u32) = u32::try_from(alloc_len) else {
            return HANDLE::null();
        };
        let at = kernel32::virtual_alloc_ex(
            ctx,
            crate::Ptr::new(0),
            alloc_u32,
            MEM_COMMIT_RESERVE,
            PAGE_READWRITE,
            false,
        );
        if at == 0 {
            return HANDLE::null();
        }
        let copy_len = pixels.len().min(alloc_len);
        if let Some(src) = pixels.get(..copy_len) {
            crate::guest::write_bytes(&mut ctx.memory, at, src);
        }
        bitmap.pixels = at;
        bitmap.dib = true;
        return gdi32::lock().new_bitmap_handle(bitmap).0;
    }

    let (w, h) = (bitmap.width, bitmap.height);
    if is_dib_monochrome(&bitmap) {
        let hbm = gdi32::new_bitmap_of(ctx, w, h, 1);
        if hbm.is_null() {
            return HANDLE::null();
        }
        let (dst_pixels, dst_stride) = match gdi32::lock().objects.get(hbm) {
            Some(gdi32::Object::Bitmap(b)) => (b.pixels, b.stride()),
            _ => return HANDLE::null(),
        };
        let src_stride = usize::try_from(bitmap.stride()).unwrap_or(0);
        let dst_stride_usize = usize::try_from(dst_stride).unwrap_or(0);
        let row_copy = src_stride.min(dst_stride_usize);
        for y in 0..h {
            let stored_y = if bitmap.is_bottom_up {
                h.saturating_sub(1).saturating_sub(y)
            } else {
                y
            };
            let src_off = usize::try_from(stored_y)
                .unwrap_or(usize::MAX)
                .saturating_mul(src_stride);
            let dst_at = u64::from(dst_pixels)
                .saturating_add(u64::from(y).saturating_mul(u64::from(dst_stride)));
            if let (Some(row), Ok(at)) = (
                pixels.get(src_off..src_off.saturating_add(row_copy)),
                u32::try_from(dst_at),
            ) {
                crate::guest::write_bytes(&mut ctx.memory, at, row);
            }
        }
        return hbm;
    }

    let hbm = gdi32::new_bitmap(ctx, w, h);
    if hbm.is_null() {
        return HANDLE::null();
    }
    let (dst_pixels, dst_stride) = match gdi32::lock().objects.get(hbm) {
        Some(gdi32::Object::Bitmap(b)) => (b.pixels, b.stride()),
        _ => return HANDLE::null(),
    };
    let Ok(w_usize) = usize::try_from(w) else {
        gdi32::DeleteObject(ctx, hbm);
        return HANDLE::null();
    };
    let Some(row_bytes) = w_usize.checked_mul(4) else {
        gdi32::DeleteObject(ctx, hbm);
        return HANDLE::null();
    };
    let mut rgba = vec![0u8; row_bytes];
    let mut bgrx = vec![0u8; row_bytes];
    let src_stride = usize::try_from(bitmap.stride()).unwrap_or(0);
    // Wine: dibdrv/dc.c init_dib_info + primitives.c convert_to_8888: 32bpp BI_RGB and
    // BI_BITFIELDS with standard 8888 masks (0x00ff0000/0x0000ff00/0x000000ff) copy all
    // 4 bytes per pixel as-is, preserving alpha on V4/V5 bitmaps.
    let raw32 = bitmap.bit_count == 32
        && bitmap.bgrx
        && (!bitmap.bitfields || bitmap.masks == [0x00ff_0000, 0x0000_ff00, 0x0000_00ff]);
    for y in 0..h {
        let stored_y = if bitmap.is_bottom_up {
            h.saturating_sub(1).saturating_sub(y)
        } else {
            y
        };
        let dst_at = u64::from(dst_pixels)
            .saturating_add(u64::from(y).saturating_mul(u64::from(dst_stride)));
        let Ok(at) = u32::try_from(dst_at) else {
            continue;
        };
        if raw32 {
            let src_off = usize::try_from(stored_y)
                .unwrap_or(usize::MAX)
                .saturating_mul(src_stride);
            if let Some(src_row) = pixels.get(src_off..src_off.saturating_add(row_bytes)) {
                crate::guest::write_bytes(&mut ctx.memory, at, src_row);
                continue;
            }
        }
        bitmap.read_pixels(pixels, stored_y, 0, w, &mut rgba);
        for (s, d) in rgba.chunks_exact(4).zip(bgrx.chunks_exact_mut(4)) {
            if let ([r, g, b, _], [db, dg, dr, dx]) = (s, d) {
                *db = *b;
                *dg = *g;
                *dr = *r;
                *dx = 0;
            }
        }
        crate::guest::write_bytes(&mut ctx.memory, at, &bgrx);
    }
    hbm
}

/// LoadImage(IMAGE_BITMAP, LR_LOADFROMFILE): a .bmp file (BITMAPFILEHEADER "BM", then a packed
/// DIB whose bits are at bfOffBits, or after the color table when it is 0) as a GDI bitmap; 0 for
/// a missing file, one that isn't "BM", a header DIB_GetBitmapInfo refuses (biSize other than
/// a core, info, V4 or V5 header's) or a width or height over 65535. The bits are copied into
/// the process heap (Wine maps the file and copies them into a new bitmap).
// Wine: dlls/user32/cursoricon.c BITMAP_Load (the LR_LOADFROMFILE branch), DIB_GetBitmapInfo
fn bitmap_from_file(ctx: &mut Context, name: &str, dib_section: bool) -> HANDLE {
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    let path = kernel32::resolve_path(name);
    let Ok(bytes) = host::fs::read(&path) else {
        kernel32::set_last_error(ERROR_FILE_NOT_FOUND);
        return HANDLE::null();
    };
    // (CreateFile's success, Wine's map_fileW: the last error is 0 from here.)
    kernel32::set_last_error(0);
    let u32_at = |o: usize| {
        bytes
            .get(o..o.checked_add(4)?)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes)
    };
    if bytes.get(..2) != Some(b"BM".as_slice()) {
        return HANDLE::null();
    }
    let Some(info) = bytes.get(14..) else {
        return HANDLE::null();
    };
    let Some(bi_size) = u32_at(14) else {
        return HANDLE::null();
    };
    if !matches!(bi_size, 12 | 40 | 108 | 124) {
        return HANDLE::null();
    }
    if bi_size != 12 {
        let (w, h) = (
            u32_at(18).unwrap_or(0) as i32,
            u32_at(22).unwrap_or(0) as i32,
        );
        if w > 65535 || h > 65535 {
            return HANDLE::null();
        }
    }
    let Some((_, after_table)) = gdi32::Bitmap::parse(info) else {
        return HANDLE::null();
    };
    // The packed DIB as parse reads it: the header and color table, then the bits from
    // bfOffBits (counted from the file's start) when it is set.
    // (parse's bits start right after the color table: their offset in `info`.)
    let table_end = (after_table.as_ptr() as usize).saturating_sub(info.as_ptr() as usize);
    let off = u32_at(10).unwrap_or(0) as usize;
    let Some(head) = info.get(..table_end) else {
        return HANDLE::null();
    };
    let mut dib = head.to_vec();
    if off != 0 {
        dib.extend_from_slice(bytes.get(off..).unwrap_or_default());
    } else {
        dib.extend_from_slice(after_table);
    }
    let Some((bitmap, pixels)) = gdi32::Bitmap::parse(&dib) else {
        return HANDLE::null();
    };
    // (Bits cut short by the file's end, a bfOffBits past it, or a size the header doesn't
    // describe (a negative biWidth): NULL. Wine's SetDIBits would read past its mapping there;
    // a handle whose bitmap is bigger than its bits is never made.)
    if pixels.len() != bitmap.pixels_len() || bitmap.pixels_len() == 0 {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "LoadImage(LR_LOADFROMFILE): a .bmp whose bits are shorter than its header says is refused (NULL)"
        );
        return HANDLE::null();
    }
    create_loaded_bitmap(ctx, bitmap, pixels, dib_section)
}

fn load_bitmap(ctx: &mut Context, hInstance: HINSTANCE, res_name: ResName) -> u32 {
    let found = kernel32::lock().find_resource_in(
        ctx,
        hInstance,
        exe::ResourceName::Id(exe::RT::BITMAP as u32),
        res_name.as_ref(),
    );
    let Some(buf) = found else {
        log::warn!("LoadBitmap({hInstance:#x}): not found");
        return 0;
    };
    // Wine: user32 cursoricon.c BITMAP_Load: a resource it can't read is 0.
    let Some((bitmap, pixels)) = gdi32::Bitmap::parse(buf) else {
        log::warn!("LoadBitmap({hInstance:#x}): not a bitmap we can read");
        return 0;
    };
    let pixels = pixels.to_vec();
    create_loaded_bitmap(ctx, bitmap, &pixels, false).to_raw()
}

/// LoadBitmapA: a bitmap resource of `hInstance` (the exe's or a DLL's of the program: Halo's
/// splash screen is in Strings.dll) as a GDI bitmap, read in place in the module's image.
// Wine: dlls/user32/cursoricon.c LoadBitmapA
#[win32_derive::dllexport]
pub fn LoadBitmapA(ctx: &mut Context, hInstance: HINSTANCE, lpBitmapName: u32) -> u32 {
    let Some(res_name) = parse_resource_name_a(ctx, lpBitmapName) else {
        crate::guest::bad_pointer("LoadBitmapA", lpBitmapName);
        return 0;
    };
    load_bitmap(ctx, hInstance, res_name)
}

/// Wine: dlls/user32/cursoricon.c LoadBitmapW.
#[win32_derive::dllexport]
pub fn LoadBitmapW(ctx: &mut Context, hInstance: HINSTANCE, lpBitmapName: u32) -> u32 {
    let Some(res_name) = parse_resource_name_w(ctx, lpBitmapName) else {
        crate::guest::bad_pointer("LoadBitmapW", lpBitmapName);
        return 0;
    };
    load_bitmap(ctx, hInstance, res_name)
}

const ACCEL_HANDLE_BASE: u32 = 0x4a00_0001;
const ACCEL_HANDLE_LIMIT: u32 = 0x4b00_0000;
const FVIRTKEY_U8: u8 = 0x01;

static ACCEL_TABLES: std::sync::Mutex<
    Option<std::collections::HashMap<u32, Vec<(u16, u16, u16)>>>,
> = std::sync::Mutex::new(None);
static NEXT_ACCEL_HANDLE: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(ACCEL_HANDLE_BASE);

pub(super) fn lookup_accel_table(handle: u32) -> Option<Vec<(u16, u16, u16)>> {
    let tables = ACCEL_TABLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    tables.as_ref()?.get(&handle).cloned()
}

fn is_created_accel_handle(handle: u32) -> bool {
    (ACCEL_HANDLE_BASE..ACCEL_HANDLE_LIMIT).contains(&handle)
}

fn create_accelerator_table(ctx: &Context, lpAccel: u32, cAccel: i32, ansi: bool) -> HACCEL {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if cAccel < 1 || lpAccel == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let count = cAccel as usize;
    if count > 0x1_0000 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(byte_len) = count.checked_mul(6) else {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let Some(raw) = crate::guest::user_bytes(&ctx.memory, lpAccel, byte_len) else {
        crate::guest::bad_pointer("CreateAcceleratorTable", lpAccel);
        return 0;
    };
    let mut entries = Vec::with_capacity(count);
    for chunk in raw.chunks_exact(6) {
        let f_virt = chunk.first().copied().unwrap_or(0);
        let key_raw = u16::from_le_bytes([
            chunk.get(2).copied().unwrap_or(0),
            chunk.get(3).copied().unwrap_or(0),
        ]);
        let cmd = u16::from_le_bytes([
            chunk.get(4).copied().unwrap_or(0),
            chunk.get(5).copied().unwrap_or(0),
        ]);
        let key = if ansi && (f_virt & FVIRTKEY_U8) == 0 {
            crate::kernel32::cp1252_to_unicode(key_raw as u8)
        } else {
            key_raw
        };
        // Wine: dlls/win32u/menu.c NtUserCreateAcceleratorTable masks fVirt to 0x7f.
        entries.push((u16::from(f_virt & 0x7f), key, cmd));
    }
    let handle = NEXT_ACCEL_HANDLE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut tables = ACCEL_TABLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    tables
        .get_or_insert_with(std::collections::HashMap::new)
        .insert(handle, entries);
    handle
}

/// Wine: dlls/user32/resource.c CreateAcceleratorTableA (converts non-FVIRTKEY ANSI keys,
/// delegates to NtUserCreateAcceleratorTable).
#[win32_derive::dllexport]
pub fn CreateAcceleratorTableA(ctx: &mut Context, lpAccel: u32, cAccel: i32) -> HACCEL {
    create_accelerator_table(ctx, lpAccel, cAccel, true)
}

/// Wine: dlls/win32u/menu.c NtUserCreateAcceleratorTable.
#[win32_derive::dllexport]
pub fn CreateAcceleratorTableW(ctx: &mut Context, lpAccel: u32, cAccel: i32) -> HACCEL {
    create_accelerator_table(ctx, lpAccel, cAccel, false)
}

fn copy_accelerator_table(
    ctx: &mut Context,
    hAccelSrc: HACCEL,
    lpAccelDst: u32,
    cAccelEntries: i32,
    ansi: bool,
) -> i32 {
    if hAccelSrc == 0 {
        return 0;
    }
    let entries = if let Some(e) = lookup_accel_table(hAccelSrc) {
        e
    } else if is_created_accel_handle(hAccelSrc) {
        return 0;
    } else {
        super::message::read_resource_accelerators(ctx, hAccelSrc)
    };
    if entries.is_empty() {
        return 0;
    }
    if lpAccelDst == 0 {
        return entries.len() as i32;
    }
    if cAccelEntries <= 0 {
        return 0;
    }
    let n = entries.len().min(cAccelEntries as usize);
    let mut out = Vec::with_capacity(n.saturating_mul(6));
    for &(f_virt, key_w, cmd) in entries.iter().take(n) {
        let f_virt_u8 = (f_virt & 0x7f) as u8;
        let key = if ansi && (f_virt_u8 & FVIRTKEY_U8) == 0 {
            u16::from(crate::kernel32::unicode_to_cp1252(key_w).unwrap_or(b'?'))
        } else {
            key_w
        };
        let kb = key.to_le_bytes();
        let cb = cmd.to_le_bytes();
        out.extend_from_slice(&[f_virt_u8, 0, kb[0], kb[1], cb[0], cb[1]]);
    }
    if !crate::guest::write_user(&mut ctx.memory, lpAccelDst, &out) {
        crate::guest::bad_pointer("CopyAcceleratorTable", lpAccelDst);
        return 0;
    }
    n as i32
}

/// Wine: dlls/user32/resource.c CopyAcceleratorTableA.
#[win32_derive::dllexport]
pub fn CopyAcceleratorTableA(
    ctx: &mut Context,
    hAccelSrc: HACCEL,
    lpAccelDst: u32,
    cAccelEntries: i32,
) -> i32 {
    copy_accelerator_table(ctx, hAccelSrc, lpAccelDst, cAccelEntries, true)
}

/// Wine: dlls/win32u/menu.c NtUserCopyAcceleratorTable.
#[win32_derive::dllexport]
pub fn CopyAcceleratorTableW(
    ctx: &mut Context,
    hAccelSrc: HACCEL,
    lpAccelDst: u32,
    cAccelEntries: i32,
) -> i32 {
    copy_accelerator_table(ctx, hAccelSrc, lpAccelDst, cAccelEntries, false)
}

/// Wine: dlls/win32u/menu.c NtUserDestroyAcceleratorTable: frees a table created by
/// CreateAcceleratorTableA/W (returning TRUE once, FALSE if already destroyed or NULL).
#[win32_derive::dllexport]
pub fn DestroyAcceleratorTable(_ctx: &mut Context, hAccel: u32) -> u32 {
    if hAccel == 0 {
        return 0;
    }
    if is_created_accel_handle(hAccel) {
        let mut tables = ACCEL_TABLES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let removed = tables.as_mut().and_then(|m| m.remove(&hAccel)).is_some();
        return u32::from(removed);
    }
    crate::faked::faked!(
        "user32",
        "DestroyAcceleratorTable: resource-backed accelerator table handle is not tracked"
    );
    1
}

pub type HCURSOR = u32;
pub type HICON = u32;
pub type HMENU = u32;

/// The module's RT_ACCELERATOR resource (its address is the handle; TranslateAccelerator doesn't
/// translate yet), or null with the lookup's error (ERROR_RESOURCE_DATA_NOT_FOUND,
/// ERROR_RESOURCE_TYPE_NOT_FOUND or ERROR_RESOURCE_NAME_NOT_FOUND).
// Wine: dlls/user32/resource.c LoadAcceleratorsA (LoadAcceleratorsW of the resource).
#[win32_derive::dllexport(nolock)]
pub fn LoadAcceleratorsA(ctx: &mut Context, hInstance: HINSTANCE, lpTableName: u32) -> HACCEL {
    let name_s;
    let name = if lpTableName >> 16 == 0 {
        exe::ResourceName::Id(lpTableName)
    } else {
        // (An unreadable name: Windows faults reading it; NULL here, issue 1022.)
        let Some(s) = super::guestmem::str_a(&ctx.memory, lpTableName) else {
            crate::guest::bad_pointer("LoadAcceleratorsA", lpTableName);
            return 0;
        };
        name_s = s.encode_utf16().collect::<Vec<u16>>();
        exe::ResourceName::Name(crate::kernel32::memory_wstr(&name_s))
    };
    // (A table not found: NULL with FindResourceW's error, the lookup's own: Wine's
    // LoadAcceleratorsW returns at once, setting none of its own.)
    kernel32::find_resource_addr(ctx, hInstance, name, exe::ResourceName::Id(9))
}

/// LoadAcceleratorsW: UTF-16 counterpart of LoadAcceleratorsA.
// Wine: dlls/user32/resource.c LoadAcceleratorsW
#[win32_derive::dllexport(nolock)]
pub fn LoadAcceleratorsW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    lpTableName: Ptr<u16>, /* WSTR */
) -> HACCEL {
    let Some(res_name) = parse_resource_name_w(ctx, lpTableName.addr) else {
        crate::guest::bad_pointer("LoadAcceleratorsW", lpTableName.addr);
        return 0;
    };
    kernel32::find_resource_addr(ctx, hInstance, res_name.as_ref(), exe::ResourceName::Id(9))
}

// Wine: dlls/user32/cursoricon.c LoadCursorW
#[win32_derive::dllexport(nolock)]
pub fn LoadCursorW(ctx: &mut Context, hInstance: HINSTANCE, lpCursorName: Ptr<u16>) -> HCURSOR {
    // Cursors and icons aren't drawn; a stable non-null handle per (module, type, name, size)
    // is enough, and we record its resource origin so CopyImage can resolve the PE resource.
    super::cursoricon::intern_standin(
        hInstance,
        standin_name(ctx, lpCursorName.addr, true),
        false,
        0,
        0,
        lpCursorName.addr,
    )
}

// Wine: dlls/user32/cursoricon.c LoadIconW
#[win32_derive::dllexport(nolock)]
pub fn LoadIconW(ctx: &mut Context, hInstance: HINSTANCE, lpIconName: Ptr<u16>) -> HICON {
    // Cursors and icons aren't drawn; a stable non-null handle per (module, type, name, size)
    // is enough, and we record its resource origin so CopyImage can resolve the PE resource.
    super::cursoricon::intern_standin(
        hInstance,
        standin_name(ctx, lpIconName.addr, true),
        true,
        0,
        0,
        lpIconName.addr,
    )
}

/// String `uID` (UTF-16, not terminated) of the module at `hInstance` (0: the exe).
fn find_string(ctx: &Context, hInstance: HINSTANCE, uID: u32) -> Option<&[u8]> {
    // Strings are stored as blocks of 16 consecutive strings.
    let (resource_id, index) = ((uID >> 4) + 1, uID & 0xF);

    let mut block = kernel32::lock().find_resource_in(
        ctx,
        hInstance,
        exe::ResourceName::Id(exe::RT::STRING as u32),
        exe::ResourceName::Id(resource_id),
    )?;

    use zerocopy::FromBytes;
    // Each block is a sequence of two byte length-prefixed strings.
    // Iterate through them to find the requested index.
    // (A block cut short, by a damaged or hand-made resource, has no such string.)
    for i in 0..=index {
        let (len, rest) = <u16>::read_from_prefix(block).ok()?;
        let (cur, next) = rest.split_at_checked(len as usize * 2)?;
        if i == index {
            return Some(cur);
        }
        block = next;
    }
    None
}

fn is_user32_module(hInstance: HINSTANCE) -> bool {
    hInstance != 0 && kernel32::lock().dlls.module_handle("user32.dll") == Some(hInstance)
}

/// user32.dll's own string table (its resources aren't in guest memory here): the strings
/// dlls/user32/tests/resource.c test_LoadStringW reads from GetModuleHandle("user32.dll") on an
/// English Windows (string_table_tests: Microsoft's values, which Wine's user32.rc matches).
fn user32_builtin_string(hInstance: HINSTANCE, id: u32) -> Option<&'static str> {
    if !is_user32_module(hInstance) {
        return None;
    }
    Some(match id {
        2 => "Error",
        13 => "&More Windows...",
        800 => "OK",
        801 => "Cancel",
        802 => "&Abort",
        803 => "&Retry",
        804 => "&Ignore",
        805 => "&Yes",
        806 => "&No",
        807 => "&Close",
        808 => "Help",
        809 => "&Try Again",
        810 => "&Continue",
        _ => return None,
    })
}

/// The string `uID` as UTF-16 little-endian bytes: user32's builtin string table when
/// `hInstance` is user32.dll (checked before `find_string` so builtin user32 doesn't fall back
/// to the EXE's string table), else the module's string table. None
/// (ERROR_RESOURCE_NAME_NOT_FOUND set: Wine: dlls/user32/resource.c LoadStringW's FindResourceW;
/// test_LoadStringW's missing-resource rows) when not found.
fn string_bytes(ctx: &Context, hInstance: HINSTANCE, uID: u32) -> Option<Vec<u8>> {
    if is_user32_module(hInstance) {
        if let Some(s) = user32_builtin_string(hInstance, uID) {
            return Some(s.encode_utf16().flat_map(u16::to_le_bytes).collect());
        }
        kernel32::set_last_error(ERROR_RESOURCE_NAME_NOT_FOUND);
        return None;
    }
    if let Some(b) = find_string(ctx, hInstance, uID) {
        return Some(b.to_vec());
    }
    kernel32::set_last_error(ERROR_RESOURCE_NAME_NOT_FOUND);
    None
}

#[win32_derive::dllexport(nolock)]
pub fn LoadStringW(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    uID: u32,
    lpBuffer: Ptr<u16>, /* WSTR */
    cchBufferMax: i32,
) -> i32 {
    // Wine: dlls/user32/resource.c LoadStringW: a NULL buffer is 0; the string is found by the
    // id's low word.
    if lpBuffer.addr == 0 {
        return 0;
    }
    if cchBufferMax <= 0 {
        if is_user32_module(hInstance) {
            if user32_builtin_string(hInstance, uID & 0xffff).is_none() {
                kernel32::set_last_error(ERROR_RESOURCE_NAME_NOT_FOUND);
            } else {
                crate::faked::faked!(
                    kind: "differs",
                    "user32",
                    "LoadStringW(cch 0) of a user32.dll string: 0 where Windows returns its length and a pointer"
                );
            }
            return 0;
        }
        let Some(bytes) = find_string(ctx, hInstance, uID & 0xffff) else {
            kernel32::set_last_error(ERROR_RESOURCE_NAME_NOT_FOUND);
            return 0;
        };
        let chars = bytes.len() / 2;
        // 0: lpBuffer receives a read-only pointer to the string in the resource (not
        // terminated), and the result is its length.
        let at = bytes.as_ptr() as usize - ctx.memory.as_ptr() as usize;
        if !crate::guest::write_user(&mut ctx.memory, lpBuffer.addr, &(at as u32).to_le_bytes()) {
            crate::guest::bad_pointer("LoadStringW", lpBuffer.addr);
            return 0;
        }
        return chars as i32;
    }
    let Some(bytes) = string_bytes(ctx, hInstance, uID & 0xffff) else {
        // No such string: 0, and an empty string in the buffer (as LoadStringA).
        let _ = crate::guest::write_user(&mut ctx.memory, lpBuffer.addr, &[0, 0]);
        return 0;
    };
    let chars = bytes.len() / 2;
    // Truncated to the buffer, which always gets a terminator.
    let n = chars.min(cchBufferMax as usize - 1);
    // (The units and the terminator, stored only if the buffer is guest memory: issue 1022.)
    let mut buf = bytes.get(..n * 2).unwrap_or_default().to_vec();
    buf.extend_from_slice(&[0, 0]);
    if !crate::guest::write_user(&mut ctx.memory, lpBuffer.addr, &buf) {
        crate::guest::bad_pointer("LoadStringW", lpBuffer.addr);
        return 0;
    }
    n as i32
}

/// LoadStringA: the string from `hInstance`'s string table (the exe's, or a DLL's of the
/// program: Halo keeps its UI strings in Strings.dll), converted to the ANSI code page (only
/// Latin-1 is mapped; anything else becomes '?'). 0 if there is no such string.
#[win32_derive::dllexport(nolock)]
pub fn LoadStringA(
    ctx: &mut Context,
    hInstance: HINSTANCE,
    uID: u32,
    lpBuffer: u32,
    cchBufferMax: i32,
) -> i32 {
    // Wine: dlls/user32/resource.c LoadStringA: a 0-length buffer is -1; the string is found by
    // the id's low word.
    if cchBufferMax == 0 {
        return -1;
    }
    let Some(bytes) = string_bytes(ctx, hInstance, uID & 0xffff) else {
        // (An empty string in the buffer too: StarCraft prints it as it is.)
        if cchBufferMax > 0 {
            ctx.memory.write::<u8>(lpBuffer, 0);
        }
        return 0;
    };
    let text: Vec<u8> = bytes
        .chunks_exact(2)
        .filter_map(|c| <[u8; 2]>::try_from(c).ok())
        .map(u16::from_le_bytes)
        // To the ANSI code page, 1252, '?' for what it lacks (Wine: LoadStringA's
        // RtlUnicodeToMultiByteN; issue 1029: Latin-1 was assumed, so U+2019 and U+2026
        // became '?' and U+0080..U+009F went out as they were).
        .map(|u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect();
    if cchBufferMax <= 0 {
        return 0; // (a read-only pointer to the resource would be returned for W only)
    }
    log::debug!(
        "LoadStringA({hInstance:#x}, {uID:#x}): {:?}",
        String::from_utf8_lossy(&text)
    );
    let n = text.len().min(cchBufferMax as usize - 1);
    // Wine: dlls/user32/resource.c LoadStringA stores the string (a bad pointer faults:
    // guest::bad_pointer, 0).
    if !crate::guest::write_cstr(&mut ctx.memory, lpBuffer, &text[..n]) {
        crate::guest::bad_pointer("LoadStringA", lpBuffer);
        return 0;
    }
    n as i32
}
