// SPDX-License-Identifier: LGPL-2.1-or-later
//! Icons and cursors made from bitmaps (issue 2295): CreateIconIndirect keeps its own copies of
//! the caller's mask and colour bitmaps, GetIconInfo hands out copies of those, and DestroyIcon
//! / DestroyCursor free them. Nothing draws them here (DrawIcon and SetCursor show nothing), so
//! no alpha bitmap is made for drawing (Wine: create_alpha_bitmap).
// provenance: wine-port dlls/user32/cursoricon.c CreateIconIndirect, stretch_blt_icon; dlls/win32u/cursoricon.c NtUserGetIconInfo, copy_bitmap (LGPL-2.1-or-later)

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Context;

use crate::HANDLE;
use crate::gdi32::{
    self, BitBlt, CreateBitmap, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    HDC, SelectObject, StretchBlt,
};

const SRCCOPY: u32 = 0x00cc_0020;
const ERROR_INVALID_CURSOR_HANDLE: u32 = 1402;

/// One icon or cursor (Wine: win32u's cursoricon_object with one frame).
struct Icon {
    is_icon: bool,
    hotspot: [u32; 2],
    /// 1 bit a pixel; twice the icon's height when there is no colour bitmap (AND above XOR).
    mask: u32,
    /// Display-compatible, or 0 for a monochrome icon.
    color: u32,
}

static ICONS: Mutex<BTreeMap<u32, Icon>> = Mutex::new(BTreeMap::new());

fn icons() -> MutexGuard<'static, BTreeMap<u32, Icon>> {
    ICONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// CreateIconIndirect's handles since destroyed: no icon any more (Wine: free_icon_handle frees
/// the user handle, so get_icon_ptr fails for it).
static FREED: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

fn freed() -> MutexGuard<'static, BTreeSet<u32>> {
    FREED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `h` was one of CreateIconIndirect's icons and has been destroyed (SetCursor refuses
/// it and doesn't answer it as the previous cursor; window.rs).
pub(crate) fn is_freed(h: u32) -> bool {
    h != 0 && freed().contains(&h)
}

/// The next of the 0x1_0000 ids new_cursor_handle tries (it wraps).
static NEXT_ID: AtomicU32 = AtomicU32::new(0);

/// A new HCURSOR/HICON (one kind of object in Windows) for CreateCursor, CreateIcon (misc.rs)
/// and CreateIconIndirect: 0xd_0000 | a 16-bit id (above LoadCursorA's and LoadIconA's
/// 0xc_0000 | id range). Wrapping, it skips the ids of live icons, and an id handed out again
/// is no destroyed icon any more; NULL when every id is a live icon. (Wine: server/user.c
/// alloc_user_entry reuses only freed entries, with a new generation in the handle's high word;
/// the high word here says what kind of handle it is, so a reused id is the same handle.)
// Ours (bookkeeping), not Wine's.
pub(super) fn new_cursor_handle() -> u32 {
    for _ in 0..0x1_0000 {
        let h = 0xd_0000 | (NEXT_ID.fetch_add(1, Ordering::Relaxed) & 0xffff);
        if !icons().contains_key(&h) {
            freed().remove(&h);
            return h;
        }
    }
    log::warn!("CreateIcon/CreateCursor: all 0x10000 handles are live icons");
    0
}

/// Tests: the id new_cursor_handle tries next (to wrap it without 0x10000 creations).
#[cfg(test)]
pub(super) fn set_next_cursor_id(id: u32) {
    NEXT_ID.store(id, Ordering::Relaxed);
}

/// Bitmap `h`'s width, height and bits a pixel, if it is a bitmap.
fn bitmap_size(h: u32) -> Option<(u32, u32, u8)> {
    match gdi32::lock().objects.get(HANDLE::from_raw(h)) {
        Some(gdi32::Object::Bitmap(b)) => Some((b.width, b.height, b.bit_count)),
        _ => None,
    }
}

/// Decodes bitmap `src` into a new 32-bpp display-compatible DDB when SelectObject refuses
/// `src` (non-1bpp/non-32bpp DDB or already selected), matching Wine's GetDIBits fallback in
/// stretch_blt_icon without requiring temporary guest buffers.
fn decode_bitmap_to_32bpp(ctx: &mut Context, src: u32) -> HANDLE {
    let bmp = match gdi32::lock().objects.get(HANDLE::from_raw(src)) {
        Some(gdi32::Object::Bitmap(b)) => b.clone(),
        _ => return HANDLE::null(),
    };
    let (w, h) = (bmp.width, bmp.height);
    if w == 0 || h == 0 {
        return HANDLE::null();
    }
    let tmp = gdi32::new_bitmap(ctx, w, h);
    if tmp.is_null() {
        return HANDLE::null();
    }
    if bmp.pixels == 0 {
        return tmp;
    }
    let (dst_pixels, dst_stride) = match gdi32::lock().objects.get(tmp) {
        Some(gdi32::Object::Bitmap(b)) => (b.pixels, b.stride()),
        _ => {
            DeleteObject(ctx, tmp);
            return HANDLE::null();
        }
    };
    let Some(src_bytes) =
        crate::guest::bytes(&ctx.memory, bmp.pixels, bmp.pixels_len()).map(<[u8]>::to_vec)
    else {
        DeleteObject(ctx, tmp);
        return HANDLE::null();
    };
    let Ok(w_usize) = usize::try_from(w) else {
        DeleteObject(ctx, tmp);
        return HANDLE::null();
    };
    let Some(row_bytes) = w_usize.checked_mul(4) else {
        DeleteObject(ctx, tmp);
        return HANDLE::null();
    };
    let mut rgba = vec![0u8; row_bytes];
    let mut bgrx = vec![0u8; row_bytes];
    for y in 0..h {
        let stored_y = if bmp.is_bottom_up {
            h.saturating_sub(1).saturating_sub(y)
        } else {
            y
        };
        bmp.read_pixels(&src_bytes, stored_y, 0, w, &mut rgba);
        for (s, d) in rgba.chunks_exact(4).zip(bgrx.chunks_exact_mut(4)) {
            if let ([r, g, b, _], [db, dg, dr, dx]) = (s, d) {
                *db = *b;
                *dg = *g;
                *dr = *r;
                *dx = 0;
            }
        }
        let dst_at = u64::from(dst_pixels)
            .saturating_add(u64::from(y).saturating_mul(u64::from(dst_stride)));
        if let Ok(at) = u32::try_from(dst_at) {
            crate::guest::write_bytes(&mut ctx.memory, at, &bgrx);
        }
    }
    tmp
}

/// Bitmap `src` (width x height) stretched into `hdc_dst`'s (0, 0, w, h).
// Wine: dlls/user32/cursoricon.c stretch_blt_icon
fn stretch_blt_icon(ctx: &mut Context, hdc_dst: HDC, w: i32, h: i32, src: u32, sw: i32, sh: i32) {
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    let prev = SelectObject(ctx, hdc, HANDLE::from_raw(src));
    if !prev.is_null() {
        StretchBlt(ctx, hdc_dst, 0, 0, w, h, hdc, 0, 0, sw, sh, SRCCOPY);
        SelectObject(ctx, hdc, prev);
    } else {
        // Wine: dlls/user32/cursoricon.c stretch_blt_icon falls back to GetDIBits + StretchDIBits
        // when SelectObject refuses the source (non-display-depth DDB or already selected).
        let tmp = decode_bitmap_to_32bpp(ctx, src);
        if !tmp.is_null() {
            let prev = SelectObject(ctx, hdc, tmp);
            if !prev.is_null() {
                StretchBlt(ctx, hdc_dst, 0, 0, w, h, hdc, 0, 0, sw, sh, SRCCOPY);
                SelectObject(ctx, hdc, prev);
            }
            DeleteObject(ctx, tmp);
        }
    }
    DeleteDC(ctx, hdc);
}

/// CreateIconIndirect: an icon or cursor from an ICONINFO (fIcon, xHotspot, yHotspot, hbmMask,
/// hbmColor). No mask: NULL, the last error untouched. The icon is the colour bitmap's size
/// (no colour bitmap: the mask's width and half its height); the mask is copied into a 1-bit
/// bitmap of that size (the whole mask when there's no colour), the colour bitmap into a
/// display-compatible one; an icon's hotspot is its centre, a cursor's the one given.
// Wine: dlls/user32/cursoricon.c CreateIconIndirect (create_cursoricon_object -> win32u
// NtUserSetCursorIconData keeps the frame).
#[win32_derive::dllexport]
pub fn CreateIconIndirect(ctx: &mut Context, piconinfo: u32) -> u32 {
    let [f_icon, x_hot, y_hot, hbm_mask, hbm_color]: [u32; 5] = ctx.memory.read(piconinfo);
    if hbm_mask == 0 {
        return 0;
    }
    // (Wine reads a non-bitmap's size uninitialised; nothing sensible comes of it: NULL here.)
    let Some((mw, mh, _)) = bitmap_size(hbm_mask) else {
        log::warn!("CreateIconIndirect: mask {hbm_mask:#x} isn't a bitmap");
        return 0;
    };
    let color_size = if hbm_color != 0 {
        match bitmap_size(hbm_color) {
            Some((w, h, _)) => Some((w, h)),
            None => {
                log::warn!("CreateIconIndirect: colour {hbm_color:#x} isn't a bitmap");
                return 0;
            }
        }
    } else {
        None
    };
    let handle = new_cursor_handle();
    if handle == 0 {
        return 0;
    }
    crate::faked::faked!(
        "user32",
        "CreateIconIndirect: a handle whose icon/cursor isn't drawn"
    );
    let (w, mut h) = color_size.unwrap_or((mw, mh));
    let (wi, hi) = (w as i32, h as i32);
    let color = if color_size.is_some() {
        CreateCompatibleBitmap(ctx, HDC::null(), wi, hi).to_raw()
    } else {
        0
    };
    let mask = CreateBitmap(ctx, wi, hi, 1, 1, 0).to_raw();

    let hdc = CreateCompatibleDC(ctx, HDC::null());
    SelectObject(ctx, hdc, HANDLE::from_raw(mask));
    stretch_blt_icon(ctx, hdc, wi, hi, hbm_mask, mw as i32, mh as i32);
    if color != 0 {
        SelectObject(ctx, hdc, HANDLE::from_raw(color));
        stretch_blt_icon(ctx, hdc, wi, hi, hbm_color, wi, hi);
    } else {
        h /= 2;
    }
    DeleteDC(ctx, hdc);

    let hotspot = if f_icon != 0 {
        // Wine: dlls/user32/cursoricon.c CreateIconIndirect, xHotspot = width / 2 (C truncation).
        [w.checked_div(2).unwrap_or(0), h.checked_div(2).unwrap_or(0)]
    } else {
        [x_hot, y_hot]
    };
    icons().insert(
        handle,
        Icon {
            is_icon: f_icon != 0,
            hotspot,
            mask,
            color,
        },
    );
    handle
}

/// A new bitmap with `bitmap`'s size and contents: 1-bit for a 1-bit one, else
/// display-compatible (Wine: CreateCompatibleBitmap of a DC with `bitmap` selected); 0 for 0.
// Wine: dlls/win32u/cursoricon.c copy_bitmap (no size: BitBlt)
fn copy_bitmap(ctx: &mut Context, bitmap: u32) -> u32 {
    if bitmap == 0 {
        return 0;
    }
    let Some((w, h, bpp)) = bitmap_size(bitmap) else {
        return 0;
    };
    let (w, h) = (w as i32, h as i32);
    let src = CreateCompatibleDC(ctx, HDC::null());
    let dst = CreateCompatibleDC(ctx, HDC::null());
    let prev_src = SelectObject(ctx, src, HANDLE::from_raw(bitmap));
    if prev_src.is_null() {
        DeleteDC(ctx, dst);
        DeleteDC(ctx, src);
        return decode_bitmap_to_32bpp(ctx, bitmap).to_raw();
    }
    let copy = if bpp == 1 {
        CreateBitmap(ctx, w, h, 1, 1, 0)
    } else {
        CreateCompatibleBitmap(ctx, src, w, h)
    };
    if !copy.is_null() {
        let prev_dst = SelectObject(ctx, dst, copy);
        if prev_dst.is_null() {
            DeleteObject(ctx, copy);
            SelectObject(ctx, src, prev_src);
            DeleteDC(ctx, dst);
            DeleteDC(ctx, src);
            return 0;
        }
        BitBlt(ctx, dst, 0, 0, w, h, src, 0, 0, SRCCOPY);
        SelectObject(ctx, dst, prev_dst);
    }
    SelectObject(ctx, src, prev_src);
    DeleteDC(ctx, dst);
    DeleteDC(ctx, src);
    copy.to_raw()
}

/// GetIconInfo: an ICONINFO for one of CreateIconIndirect's icons, with copies of its bitmaps
/// (the caller deletes them). Any other handle: FALSE, ERROR_INVALID_CURSOR_HANDLE.
// Wine: dlls/user32/cursoricon.c GetIconInfo -> dlls/win32u/cursoricon.c NtUserGetIconInfo
#[win32_derive::dllexport]
pub fn GetIconInfo(ctx: &mut Context, hIcon: u32, piconinfo: u32) -> bool {
    let found = icons()
        .get(&hIcon)
        .map(|i| (i.is_icon, i.hotspot, i.mask, i.color));
    let Some((is_icon, [x, y], mask, color)) = found else {
        if super::cursor_file::is_file_cursor(hIcon) {
            // (Its 0xd0_xxxx handles aren't the 0xd_xxxx ones below.)
            crate::faked::faked!(
                "user32",
                "GetIconInfo: FALSE for a LoadCursorFromFile cursor (no bitmaps kept for it)"
            );
        } else if matches!(hIcon >> 16, 0xc | 0xd) && !is_freed(hIcon) {
            // LoadIcon/LoadCursor's and CreateIcon/CreateCursor's stand-ins have no bitmaps.
            crate::faked::faked!(
                "user32",
                "GetIconInfo: FALSE for a loaded or CreateIcon/CreateCursor icon (no bitmaps kept for it)"
            );
        }
        crate::kernel32::set_last_error(ERROR_INVALID_CURSOR_HANDLE);
        return false;
    };
    let hbm_color = copy_bitmap(ctx, color);
    let hbm_mask = copy_bitmap(ctx, mask);
    if hbm_mask == 0 || (hbm_color == 0 && color != 0) {
        for b in [hbm_mask, hbm_color] {
            if b != 0 {
                DeleteObject(ctx, HANDLE::from_raw(b));
            }
        }
        return false;
    }
    ctx.memory
        .write(piconinfo, [is_icon as u32, x, y, hbm_mask, hbm_color]);
    true
}

/// DestroyIcon / DestroyCursor of one of CreateIconIndirect's icons: its bitmaps are deleted
/// and the handle is no icon from then on; FALSE (the last error untouched) when it is the
/// current cursor, which is freed all the same. An icon destroyed before: FALSE. None for any
/// other handle (the caller's answer).
// Wine: dlls/win32u/cursoricon.c NtUserDestroyCursor -> free_icon_handle (free_icon_frame)
pub(crate) fn destroy(ctx: &mut Context, h: u32) -> Option<bool> {
    let Some(icon) = icons().remove(&h) else {
        return is_freed(h).then_some(false);
    };
    freed().insert(h);
    for b in [icon.mask, icon.color] {
        if b != 0 {
            DeleteObject(ctx, HANDLE::from_raw(b));
        }
    }
    Some(super::GetCursor(ctx) != h)
}
