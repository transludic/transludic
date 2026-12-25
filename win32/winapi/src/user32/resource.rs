// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::*;

use super::*;
use crate::{Ptr, gdi32, handle::HANDLE, kernel32, stub};

#[win32_derive::dllexport]
pub fn LoadCursorA(_ctx: &mut Context, _hInstance: HINSTANCE, lpCursorName: Ptr<u8>) -> HCURSOR {
    // Cursors and icons aren't drawn; a stable non-null handle per resource is enough.
    0xc_0000 | (lpCursorName.addr & 0xffff)
}

#[win32_derive::dllexport]
pub fn LoadIconA(_ctx: &mut Context, _hInstance: HINSTANCE, lpIconName: Ptr<u8>) -> HICON {
    // Cursors and icons aren't drawn; a stable non-null handle per resource is enough.
    0xc_0000 | (lpIconName.addr & 0xffff)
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

/// LoadImageA: a bitmap resource as a GDI bitmap (as LoadBitmapA, from any of the program's
/// modules), an icon or cursor as LoadIconA/LoadCursorA's handle (they aren't drawn), and 0 for
/// any other type, as Wine's.
// Wine: dlls/user32/cursoricon.c LoadImageA, LoadImageW (IMAGE_BITMAP -> BITMAP_Load,
// IMAGE_ICON/IMAGE_CURSOR -> CURSORICON_Load, others 0)
#[win32_derive::dllexport]
pub fn LoadImageA(
    ctx: &mut Context,
    hInst: HINSTANCE,
    name: Ptr<u8>,
    typ: u32,
    cx: u32,
    cy: u32,
    fuLoad: u32,
) -> HANDLE {
    if fuLoad & LR_LOADFROMFILE != 0 {
        if typ == IMAGE_BITMAP {
            // (An integer "name" has no file; Wine's map_fileW fails on it.)
            let Some(file) = (!is_intresource(name.addr))
                .then(|| super::guest_text(ctx, name.addr, true))
                .flatten()
            else {
                return HANDLE::null();
            };
            if cx != 0 || cy != 0 {
                crate::faked::faked!(
                    "user32",
                    "LoadImageA(IMAGE_BITMAP, LR_LOADFROMFILE): cx/cy ignored (the bitmap isn't stretched)"
                );
            }
            if fuLoad & (LR_LOADTRANSPARENT | LR_LOADMAP3DCOLORS) != 0 {
                crate::faked::faked!(
                    "user32",
                    "LoadImageA(IMAGE_BITMAP, LR_LOADFROMFILE): LR_LOADTRANSPARENT/LR_LOADMAP3DCOLORS ignored (the color table isn't remapped)"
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
            "LoadImageA(IMAGE_ICON/CURSOR, LR_LOADFROMFILE) refused: 0"
        );
        return HANDLE::null();
    }
    match typ {
        IMAGE_ICON | IMAGE_CURSOR => {
            // CURSORICON_Load's icon: no cursor or icon is drawn, so a stable non-null handle
            // per resource, as LoadIconA/LoadCursorA give.
            crate::faked::faked!("user32", "LoadImageA(IMAGE_ICON/CURSOR): an undrawn handle");
            return HANDLE::from_raw(0xc_0000 | (name.addr & 0xffff));
        }
        IMAGE_BITMAP => {}
        _ => return HANDLE::null(),
    }
    let wide: widestring::U16String;
    let res_name = if is_intresource(name.addr) {
        exe::ResourceName::Id(name.addr)
    } else {
        // (An unreadable name: Windows faults reading it; NULL here, issue 1022.)
        let Some(s) = super::guestmem::str_a(&ctx.memory, name.addr) else {
            crate::guest::bad_pointer("LoadImageA", name.addr);
            return HANDLE::null();
        };
        wide = widestring::U16String::from_str(&s);
        exe::ResourceName::Name(&wide)
    };
    let found = kernel32::lock().find_resource_in(
        ctx,
        hInst,
        exe::ResourceName::Id(exe::RT::BITMAP as u32),
        res_name,
    );
    let Some(buf) = found else {
        log::warn!("LoadImageA({hInst:#x}, {:#x}): not found", name.addr);
        kernel32::set_last_error(ERROR_RESOURCE_NAME_NOT_FOUND);
        return HANDLE::null();
    };
    // A resource that isn't a DIB Wine would take: NULL (Wine: user32 cursoricon.c
    // BITMAP_Load, bitmap_info_size failing).
    let Some((bitmap, pixels)) = gdi32::Bitmap::parse(buf) else {
        log::warn!(
            "LoadImageA({hInst:#x}, {:#x}): not a bitmap we can read",
            name.addr
        );
        return HANDLE::null();
    };
    if (cx != 0 && cx != bitmap.width) || (cy != 0 && cy != bitmap.height) {
        // BITMAP_Load stretches to the asked size; this one stays as the resource has it.
        crate::faked::faked!("user32", "LoadImageA: bitmap not stretched to cx/cy");
    }
    let pixels = pixels.to_vec();
    create_loaded_bitmap(ctx, bitmap, &pixels, fuLoad & LR_CREATEDIBSECTION != 0)
}

/// Wine: dlls/user32/cursoricon.c is_dib_monochrome: 1-bpp with [black, white] colour table.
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
        let at = kernel32::VirtualAlloc(
            ctx,
            crate::Ptr::new(0),
            alloc_u32,
            MEM_COMMIT_RESERVE,
            PAGE_READWRITE,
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

/// LoadBitmapA: a bitmap resource of `hInstance` (the exe's or a DLL's of the program: Halo's
/// splash screen is in Strings.dll) as a display-compatible GDI bitmap (1-bpp for monochrome,
/// 32-bpp for colour).
// Wine: dlls/user32/cursoricon.c LoadBitmapA -> BITMAP_Load
#[win32_derive::dllexport]
pub fn LoadBitmapA(ctx: &mut Context, hInstance: HINSTANCE, lpBitmapName: u32) -> u32 {
    if !is_intresource(lpBitmapName) {
        log::warn!("LoadBitmapA: named bitmaps aren't supported");
        return 0;
    }
    let found = kernel32::lock().find_resource_in(
        ctx,
        hInstance,
        exe::ResourceName::Id(exe::RT::BITMAP as u32),
        exe::ResourceName::Id(lpBitmapName),
    );
    let Some(buf) = found else {
        log::warn!("LoadBitmapA({hInstance:#x}, {lpBitmapName}): not found");
        return 0;
    };
    // Wine: user32 cursoricon.c BITMAP_Load: a resource it can't read is 0.
    let Some((bitmap, pixels)) = gdi32::Bitmap::parse(buf) else {
        log::warn!("LoadBitmapA({hInstance:#x}, {lpBitmapName}): not a bitmap we can read");
        return 0;
    };
    let pixels = pixels.to_vec();
    create_loaded_bitmap(ctx, bitmap, &pixels, false).to_raw()
}

pub type HCURSOR = u32;
pub type HICON = u32;
pub type HMENU = u32;

/// The module's RT_ACCELERATOR resource (its address is the handle; TranslateAccelerator doesn't
/// translate yet), or null with the lookup's error (ERROR_RESOURCE_DATA_NOT_FOUND,
/// ERROR_RESOURCE_TYPE_NOT_FOUND or ERROR_RESOURCE_NAME_NOT_FOUND).
// Wine: dlls/user32/resource.c LoadAcceleratorsA (LoadAcceleratorsW of the resource).
#[win32_derive::dllexport]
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

#[win32_derive::dllexport(stub)]
pub fn LoadAcceleratorsW(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpTableName: Ptr<u16>, /* WSTR */
) -> HACCEL {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn LoadCursorW(_ctx: &mut Context, _hInstance: HINSTANCE, lpCursorName: Ptr<u16>) -> HCURSOR {
    // Cursors and icons aren't drawn; a stable non-null handle per resource is enough.
    0xc_0000 | (lpCursorName.addr & 0xffff)
}

#[win32_derive::dllexport]
pub fn LoadIconW(_ctx: &mut Context, _hInstance: HINSTANCE, lpIconName: Ptr<u16>) -> HICON {
    // Cursors and icons aren't drawn; a stable non-null handle per resource is enough.
    0xc_0000 | (lpIconName.addr & 0xffff)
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

/// user32.dll's own string table (its resources aren't in guest memory here): the strings
/// dlls/user32/tests/resource.c test_LoadStringW reads from GetModuleHandle("user32.dll") on an
/// English Windows (string_table_tests: Microsoft's values, which Wine's user32.rc matches).
fn user32_builtin_string(hInstance: HINSTANCE, id: u32) -> Option<&'static str> {
    if hInstance == 0 || kernel32::lock().dlls.module_handle("user32.dll") != Some(hInstance) {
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

/// The string `uID` as UTF-16 little-endian bytes: the module's string table, else user32's
/// builtin one. None (ERROR_RESOURCE_NAME_NOT_FOUND set: Wine: dlls/user32/resource.c
/// LoadStringW's FindResourceW; test_LoadStringW's missing-resource rows) when neither has it.
fn string_bytes(ctx: &Context, hInstance: HINSTANCE, uID: u32) -> Option<Vec<u8>> {
    if let Some(b) = find_string(ctx, hInstance, uID) {
        return Some(b.to_vec());
    }
    if let Some(s) = user32_builtin_string(hInstance, uID) {
        return Some(s.encode_utf16().flat_map(u16::to_le_bytes).collect());
    }
    kernel32::set_last_error(ERROR_RESOURCE_NAME_NOT_FOUND);
    None
}

#[win32_derive::dllexport]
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
        let Some(bytes) = find_string(ctx, hInstance, uID & 0xffff) else {
            // (No resource to point into: user32's builtin strings aren't in guest memory.)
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
#[win32_derive::dllexport]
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
