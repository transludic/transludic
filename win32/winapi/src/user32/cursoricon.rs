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

/// Size of an icon/cursor handle, if valid (Wine: dlls/user32/static.c get_icon_size).
pub(crate) fn icon_size(hicon: u32) -> Option<(i32, i32)> {
    if hicon == 0 || is_freed(hicon) {
        return None;
    }
    if let Some(icon) = icons().get(&hicon) {
        if icon.color != 0 {
            let (w, h, _) = bitmap_size(icon.color)?;
            return Some((w as i32, h as i32));
        }
        let (w, h, _) = bitmap_size(icon.mask)?;
        return Some((w as i32, (h >> 1) as i32));
    }
    if hicon & 0xffff_0000 == 0xc_0000 {
        return Some((
            super::misc::system_metric(11),
            super::misc::system_metric(12),
        ));
    }
    None
}

/// Bitmap `h`'s width, height, bits a pixel, DIB flag, 16-bit masks, and palette, if it is a bitmap.
fn bitmap_meta(h: u32) -> Option<(u32, u32, u8, bool, [u32; 3], Vec<gdi32::COLORREF>)> {
    match gdi32::lock().objects.get(HANDLE::from_raw(h)) {
        Some(gdi32::Object::Bitmap(b)) => Some((
            b.width,
            b.height,
            b.bit_count,
            b.dib,
            b.masks,
            b.palette.to_vec(),
        )),
        _ => None,
    }
}

/// Create a DIB section matching the source bitmap's format (with size `w` x `h`).
// Wine: dlls/user32/cursoricon.c CopyImage (LR_CREATEDIBSECTION)
fn create_dib_for_copy(
    ctx: &mut Context,
    hdc: HDC,
    w: i32,
    h: i32,
    bpp: u8,
    masks: [u32; 3],
    palette: &[gdi32::COLORREF],
) -> gdi32::HBITMAP {
    let bit_count = if matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        u16::from(bpp)
    } else {
        32
    };
    let bitfields = bit_count == 16 && masks != crate::bitmap_format::MASKS_555;
    let mut color_table: Vec<[u8; 4]> = Vec::new();
    if bit_count <= 8 {
        if !palette.is_empty() {
            for c in palette.iter().take(256) {
                let [r, g, b] = c.to_rgb();
                color_table.push([b, g, r, 0]);
            }
        } else if bit_count == 1 {
            color_table.push([0, 0, 0, 0]);
            color_table.push([0xff, 0xff, 0xff, 0]);
        } else {
            let n = (1usize << bit_count).min(256);
            crate::faked::faked!(
                "user32",
                "CopyImage(LR_CREATEDIBSECTION): paletteless indexed bitmap uses grayscale color table"
            );
            let denom = (n.saturating_sub(1)).max(1);
            for i in 0..n {
                let v = i.saturating_mul(255).checked_div(denom).unwrap_or(0) as u8;
                color_table.push([v, v, v, 0]);
            }
        }
    }
    let mut bmi = Vec::with_capacity(40 + color_table.len().saturating_mul(4) + 12);
    let put32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    let put16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    put32(&mut bmi, 40); // biSize
    put32(&mut bmi, w as u32); // biWidth
    put32(&mut bmi, h as u32); // biHeight
    put16(&mut bmi, 1); // biPlanes
    put16(&mut bmi, bit_count); // biBitCount
    put32(&mut bmi, if bitfields { 3 } else { 0 }); // biCompression (BI_BITFIELDS / BI_RGB)
    put32(&mut bmi, 0); // biSizeImage
    put32(&mut bmi, 0); // biXPelsPerMeter
    put32(&mut bmi, 0); // biYPelsPerMeter
    put32(&mut bmi, color_table.len() as u32); // biClrUsed
    put32(&mut bmi, 0); // biClrImportant
    if bitfields {
        for m in masks {
            put32(&mut bmi, m);
        }
    } else {
        for q in color_table {
            bmi.extend_from_slice(&q);
        }
    }
    super::controls::with_guest_bytes(ctx, &bmi, |ctx, addr| {
        gdi32::CreateDIBSection(ctx, hdc, crate::Ptr::new(addr), 0, crate::Ptr::new(0), 0, 0)
    })
}

/// Bitmap `h`'s width, height and bits a pixel, if it is a bitmap.
fn bitmap_size(h: u32) -> Option<(u32, u32, u8)> {
    match gdi32::lock().objects.get(HANDLE::from_raw(h)) {
        Some(gdi32::Object::Bitmap(b)) => Some((b.width, b.height, b.bit_count)),
        _ => None,
    }
}

/// Bitmap `src` (width x height) stretched into `hdc_dst`'s (0, 0, w, h).
// Wine: dlls/user32/cursoricon.c stretch_blt_icon
fn stretch_blt_icon(ctx: &mut Context, hdc_dst: HDC, w: i32, h: i32, src: u32, sw: i32, sh: i32) {
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    if SelectObject(ctx, hdc, HANDLE::from_raw(src)).is_null() {
        // Wine copies such a bitmap (one selected into another DC) through GetDIBits and
        // StretchDIBits instead.
        crate::faked::faked!(
            "user32",
            "CreateIconIndirect: a bitmap that can't be selected isn't copied into the icon (Wine: GetDIBits + StretchDIBits)"
        );
    } else {
        StretchBlt(ctx, hdc_dst, 0, 0, w, h, hdc, 0, 0, sw, sh, SRCCOPY);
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
    create_icon_from_bitmaps(ctx, f_icon != 0, x_hot, y_hot, hbm_mask, hbm_color)
}

fn create_icon_from_bitmaps(
    ctx: &mut Context,
    is_icon: bool,
    x_hot: u32,
    y_hot: u32,
    hbm_mask: u32,
    hbm_color: u32,
) -> u32 {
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

    let hotspot = if is_icon {
        // Wine: dlls/user32/cursoricon.c CreateIconIndirect, xHotspot = width / 2 (C truncation).
        [w.checked_div(2).unwrap_or(0), h.checked_div(2).unwrap_or(0)]
    } else {
        [x_hot, y_hot]
    };
    icons().insert(
        handle,
        Icon {
            is_icon,
            hotspot,
            mask,
            color,
        },
    );
    handle
}

/// Combined 1bpp (width x 2*height) mask bitmap holding AND plane above XOR plane.
// Wine: dlls/user32/cursoricon.c create_masked_bitmap
fn create_masked_bitmap(
    ctx: &mut Context,
    width: i32,
    height: i32,
    and_bits: u32,
    xor_bits: u32,
) -> u32 {
    if width <= 0 || height <= 0 {
        return 0;
    }
    let row = ((width as usize).saturating_add(15) >> 4).saturating_mul(2);
    let plane = row.saturating_mul(height as usize);
    let total = plane.saturating_mul(2);
    if total == 0 || total > 0x40_0000 {
        return 0;
    }
    let mut combined = vec![0u8; total];
    if and_bits != 0
        && let Some(src) = crate::guest::user_bytes(&ctx.memory, and_bits, plane)
    {
        for (d, &s) in combined.iter_mut().take(plane).zip(src.iter()) {
            *d = s;
        }
    }
    if xor_bits != 0
        && let Some(src) = crate::guest::user_bytes(&ctx.memory, xor_bits, plane)
    {
        for (d, &s) in combined.iter_mut().skip(plane).take(plane).zip(src.iter()) {
            *d = s;
        }
    }
    let Some(buf) = u32::try_from(total).ok().and_then(|n| {
        crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, n)
    }) else {
        return CreateBitmap(ctx, width, height.saturating_mul(2), 1, 1, 0).to_raw();
    };
    crate::guest::write_bytes(&mut ctx.memory, buf, &combined);
    let bmp = CreateBitmap(ctx, width, height.saturating_mul(2), 1, 1, buf).to_raw();
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, buf);
    bmp
}

/// Wine: dlls/user32/cursoricon.c CreateCursor.
pub(crate) fn create_cursor(
    ctx: &mut Context,
    x_hot: i32,
    y_hot: i32,
    width: i32,
    height: i32,
    and_bits: u32,
    xor_bits: u32,
) -> u32 {
    if width <= 0 || height <= 0 {
        return 0;
    }
    let mask = create_masked_bitmap(ctx, width, height, and_bits, xor_bits);
    if mask == 0 {
        return 0;
    }
    let res = create_icon_from_bitmaps(ctx, false, x_hot as u32, y_hot as u32, mask, 0);
    DeleteObject(ctx, HANDLE::from_raw(mask));
    res
}

/// Wine: dlls/user32/cursoricon.c CreateIcon.
pub(crate) fn create_icon(
    ctx: &mut Context,
    width: i32,
    height: i32,
    planes: u32,
    bpp: u32,
    and_bits: u32,
    xor_bits: u32,
) -> u32 {
    if width <= 0 || height <= 0 {
        return 0;
    }
    if bpp == 1 {
        let mask = create_masked_bitmap(ctx, width, height, and_bits, xor_bits);
        if mask == 0 {
            return 0;
        }
        let res = create_icon_from_bitmaps(
            ctx,
            true,
            (width >> 1) as u32,
            (height >> 1) as u32,
            mask,
            0,
        );
        DeleteObject(ctx, HANDLE::from_raw(mask));
        res
    } else {
        let color = CreateBitmap(ctx, width, height, planes, bpp, xor_bits).to_raw();
        let mask = CreateBitmap(ctx, width, height, 1, 1, and_bits).to_raw();
        let res = create_icon_from_bitmaps(
            ctx,
            true,
            (width >> 1) as u32,
            (height >> 1) as u32,
            mask,
            color,
        );
        if mask != 0 {
            DeleteObject(ctx, HANDLE::from_raw(mask));
        }
        if color != 0 {
            DeleteObject(ctx, HANDLE::from_raw(color));
        }
        res
    }
}

/// Copy `h_icon` into a new icon handle (optionally stretched to `target_size`). If `h_icon`
/// has no bitmaps in `ICONS` (e.g. a LoadIcon stand-in or default), creates a fresh monochrome
/// icon of `target_size.unwrap_or((32, 32))`.
// Wine: dlls/user32/cursoricon.c CopyImage (IMAGE_ICON)
pub(crate) fn copy_icon_sized(
    ctx: &mut Context,
    h_icon: u32,
    target_size: Option<(i32, i32)>,
) -> u32 {
    copy_icon_or_cursor_sized(ctx, h_icon, target_size, true)
}

fn copy_icon_or_cursor_sized(
    ctx: &mut Context,
    h_icon: u32,
    target_size: Option<(i32, i32)>,
    fallback_is_icon: bool,
) -> u32 {
    let found = icons()
        .get(&h_icon)
        .map(|i| (i.is_icon, i.hotspot, i.mask, i.color));
    let Some((is_icon, hotspot, mask, color)) = found else {
        let (w, h) = target_size.unwrap_or((32, 32));
        return if fallback_is_icon {
            create_icon(ctx, w, h, 1, 1, 0, 0)
        } else {
            create_cursor(ctx, w >> 1, h >> 1, w, h, 0, 0)
        };
    };
    let Some((tw, th)) = target_size else {
        let new_mask = copy_bitmap(ctx, mask);
        let new_color = copy_bitmap(ctx, color);
        let handle = new_cursor_handle();
        if handle == 0 {
            for b in [new_mask, new_color] {
                if b != 0 {
                    DeleteObject(ctx, HANDLE::from_raw(b));
                }
            }
            return 0;
        }
        icons().insert(
            handle,
            Icon {
                is_icon,
                hotspot,
                mask: new_mask,
                color: new_color,
            },
        );
        return handle;
    };
    let Some((mw, mh, _)) = bitmap_size(mask) else {
        return create_icon(ctx, tw, th, 1, 1, 0, 0);
    };
    let mask_h = if color != 0 { th } else { th.saturating_mul(2) };
    let new_mask = CreateBitmap(ctx, tw, mask_h, 1, 1, 0).to_raw();
    let new_color = if color != 0 {
        CreateCompatibleBitmap(ctx, HDC::null(), tw, th).to_raw()
    } else {
        0
    };
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    SelectObject(ctx, hdc, HANDLE::from_raw(new_mask));
    stretch_blt_icon(ctx, hdc, tw, mask_h, mask, mw as i32, mh as i32);
    if new_color != 0 {
        let (cw, ch) = bitmap_size(color).map_or((tw as u32, th as u32), |(w, h, _)| (w, h));
        SelectObject(ctx, hdc, HANDLE::from_raw(new_color));
        stretch_blt_icon(ctx, hdc, tw, th, color, cw as i32, ch as i32);
    }
    DeleteDC(ctx, hdc);
    let handle = new_cursor_handle();
    if handle == 0 {
        for b in [new_mask, new_color] {
            if b != 0 {
                DeleteObject(ctx, HANDLE::from_raw(b));
            }
        }
        return 0;
    }
    let hs = if is_icon {
        [(tw >> 1) as u32, (th >> 1) as u32]
    } else {
        hotspot
    };
    icons().insert(
        handle,
        Icon {
            is_icon,
            hotspot: hs,
            mask: new_mask,
            color: new_color,
        },
    );
    handle
}

/// Per-window icons `[ICON_SMALL, ICON_BIG, ICON_SMALL2]`.
static WIN_ICONS: Mutex<BTreeMap<u32, [u32; 3]>> = Mutex::new(BTreeMap::new());

fn win_icons() -> MutexGuard<'static, BTreeMap<u32, [u32; 3]>> {
    WIN_ICONS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn forget_window_icons(ctx: &mut Context, hwnd: u32) {
    let old = win_icons().remove(&hwnd);
    if let Some(slots) = old
        && slots[2] != 0
    {
        let _ = destroy(ctx, slots[2]);
    }
}

/// Wine: dlls/win32u/defwnd.c set_window_icon (WM_SETICON).
pub(crate) fn set_window_icon(ctx: &mut Context, hwnd: u32, icon_type: u32, h_icon: u32) -> u32 {
    if !super::wnd::is_window(hwnd) {
        return 0;
    }
    let mut to_destroy = 0u32;
    let prev = {
        let mut map = win_icons();
        let slots = map.entry(hwnd).or_insert([0; 3]);
        match icon_type {
            0 => {
                if h_icon != 0 {
                    to_destroy = std::mem::replace(&mut slots[2], 0);
                }
                std::mem::replace(&mut slots[0], h_icon)
            }
            1 => {
                to_destroy = std::mem::replace(&mut slots[2], 0);
                std::mem::replace(&mut slots[1], h_icon)
            }
            2 => std::mem::replace(&mut slots[2], h_icon),
            _ => 0,
        }
    };
    if to_destroy != 0 {
        let _ = destroy(ctx, to_destroy);
    }
    prev
}

/// Wine: dlls/win32u/defwnd.c get_window_icon (WM_GETICON).
pub(crate) fn get_window_icon(ctx: &mut Context, hwnd: u32, icon_type: u32) -> u32 {
    if !super::wnd::is_window(hwnd) {
        return 0;
    }
    let slots = win_icons().get(&hwnd).copied().unwrap_or([0; 3]);
    match icon_type {
        0 => slots[0],
        1 => slots[1],
        2 => {
            // Wine: dlls/win32u/defwnd.c:366-368: ICON_SMALL2 returns hIconSmall if set,
            // otherwise the synthesized small copy of the window's own ICON_BIG (slots[1]),
            // or 0 when neither is set (never falling back to class icons).
            if slots[0] != 0 {
                return slots[0];
            }
            if slots[2] != 0 {
                return slots[2];
            }
            if slots[1] == 0 {
                return 0;
            }
            let sm_w = super::GetSystemMetrics(ctx, 49).max(1); // SM_CXSMICON
            let sm_h = super::GetSystemMetrics(ctx, 50).max(1); // SM_CYSMICON
            let small2 = copy_icon_sized(ctx, slots[1], Some((sm_w, sm_h)));
            win_icons().entry(hwnd).or_insert([0; 3])[2] = small2;
            small2
        }
        _ => 0,
    }
}

/// Wine: dlls/user32/cursoricon.c CopyImage.
#[win32_derive::dllexport]
pub fn CopyImage(
    ctx: &mut Context,
    hImage: u32,
    uType: u32,
    cxDesired: i32,
    cyDesired: i32,
    fuFlags: u32,
) -> u32 {
    const IMAGE_BITMAP: u32 = 0;
    const IMAGE_ICON: u32 = 1;
    const IMAGE_CURSOR: u32 = 2;
    const LR_MONOCHROME: u32 = 0x0001;
    const LR_COPYRETURNORG: u32 = 0x0004;
    const LR_COPYDELETEORG: u32 = 0x0008;
    const LR_DEFAULTSIZE: u32 = 0x0040;
    const LR_CREATEDIBSECTION: u32 = 0x2000;
    const ERROR_INVALID_HANDLE: u32 = 6;
    const ERROR_INVALID_PARAMETER: u32 = 87;

    match uType {
        IMAGE_BITMAP => {
            let Some((sw, sh, bpp, src_dib, masks, palette)) = bitmap_meta(hImage) else {
                crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
                return 0;
            };
            let w = if cxDesired > 0 { cxDesired } else { sw as i32 };
            let h = if cyDesired > 0 { cyDesired } else { sh as i32 };
            if w <= 0 || h <= 0 {
                return 0;
            }
            let want_dib = fuFlags & LR_CREATEDIBSECTION != 0;
            if fuFlags & LR_COPYRETURNORG != 0
                && w == sw as i32
                && h == sh as i32
                && (!want_dib || src_dib)
            {
                return hImage;
            }
            let src_dc = CreateCompatibleDC(ctx, HDC::null());
            let dst_dc = CreateCompatibleDC(ctx, HDC::null());
            if src_dc.is_null() || dst_dc.is_null() {
                if !src_dc.is_null() {
                    DeleteDC(ctx, src_dc);
                }
                if !dst_dc.is_null() {
                    DeleteDC(ctx, dst_dc);
                }
                return 0;
            }
            let old_src = SelectObject(ctx, src_dc, HANDLE::from_raw(hImage));
            // Wine: dlls/user32/cursoricon.c CopyImage: LR_MONOCHROME is ignored when
            // LR_CREATEDIBSECTION is present.
            let dst = if want_dib {
                create_dib_for_copy(ctx, dst_dc, w, h, bpp, masks, &palette)
            } else if fuFlags & LR_MONOCHROME != 0 || bpp == 1 {
                CreateBitmap(ctx, w, h, 1, 1, 0)
            } else {
                CreateCompatibleBitmap(ctx, src_dc, w, h)
            };
            if !dst.is_null() {
                let old_dst = SelectObject(ctx, dst_dc, dst);
                if w == sw as i32 && h == sh as i32 {
                    BitBlt(ctx, dst_dc, 0, 0, w, h, src_dc, 0, 0, SRCCOPY);
                } else {
                    StretchBlt(
                        ctx, dst_dc, 0, 0, w, h, src_dc, 0, 0, sw as i32, sh as i32, SRCCOPY,
                    );
                }
                SelectObject(ctx, dst_dc, old_dst);
            }
            SelectObject(ctx, src_dc, old_src);
            DeleteDC(ctx, src_dc);
            DeleteDC(ctx, dst_dc);
            if !dst.is_null() && fuFlags & LR_COPYDELETEORG != 0 {
                DeleteObject(ctx, HANDLE::from_raw(hImage));
            }
            dst.to_raw()
        }
        IMAGE_ICON | IMAGE_CURSOR => {
            let Some((orig_w, orig_h)) = icon_size(hImage) else {
                crate::kernel32::set_last_error(ERROR_INVALID_CURSOR_HANDLE);
                return 0;
            };
            let (def_w, def_h) = if uType == IMAGE_CURSOR {
                (
                    super::GetSystemMetrics(ctx, 13).max(1), // SM_CXCURSOR
                    super::GetSystemMetrics(ctx, 14).max(1), // SM_CYCURSOR
                )
            } else {
                (
                    super::GetSystemMetrics(ctx, 11).max(1), // SM_CXICON
                    super::GetSystemMetrics(ctx, 12).max(1), // SM_CYICON
                )
            };
            let w = if cxDesired > 0 {
                cxDesired
            } else if fuFlags & LR_DEFAULTSIZE != 0 {
                def_w
            } else {
                orig_w
            };
            let h = if cyDesired > 0 {
                cyDesired
            } else if fuFlags & LR_DEFAULTSIZE != 0 {
                def_h
            } else {
                orig_h
            };
            if fuFlags & LR_COPYRETURNORG != 0 && w == orig_w && h == orig_h {
                return hImage;
            }
            let out = copy_icon_or_cursor_sized(ctx, hImage, Some((w, h)), uType == IMAGE_ICON);
            if out != 0 && fuFlags & LR_COPYDELETEORG != 0 {
                super::DestroyIcon(ctx, hImage);
            }
            out
        }
        _ => {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            0
        }
    }
}

/// Wine: dlls/win32u/window.c NtUserInternalGetWindowIcon.
pub(crate) fn internal_get_window_icon(ctx: &mut Context, hwnd: u32, icon_type: u32) -> u32 {
    let slots = win_icons().get(&hwnd).copied().unwrap_or([0; 3]);
    let h = super::HWND::from_raw(hwnd);
    let sm_w = super::GetSystemMetrics(ctx, 49).max(1);
    let sm_h = super::GetSystemMetrics(ctx, 50).max(1);
    let big_w = super::GetSystemMetrics(ctx, 11).max(1);
    let big_h = super::GetSystemMetrics(ctx, 12).max(1);
    match icon_type {
        1 => {
            // ICON_BIG
            let src = if slots[1] != 0 {
                slots[1]
            } else {
                super::GetClassLongA(ctx, h, -14)
            };
            if src != 0 {
                copy_icon_sized(ctx, src, None)
            } else {
                copy_icon_sized(ctx, 0, Some((big_w, big_h)))
            }
        }
        0 | 2 => {
            // ICON_SMALL / ICON_SMALL2
            if slots[0] != 0 {
                return copy_icon_sized(ctx, slots[0], None);
            }
            if slots[2] != 0 {
                return copy_icon_sized(ctx, slots[2], None);
            }
            let csm = super::GetClassLongA(ctx, h, -34);
            if csm != 0 {
                return copy_icon_sized(ctx, csm, None);
            }
            let src = if slots[1] != 0 {
                slots[1]
            } else {
                super::GetClassLongA(ctx, h, -14)
            };
            copy_icon_sized(ctx, src, Some((sm_w, sm_h)))
        }
        _ => 0,
    }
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
    SelectObject(ctx, src, HANDLE::from_raw(bitmap));
    let copy = if bpp == 1 {
        CreateBitmap(ctx, w, h, 1, 1, 0)
    } else {
        CreateCompatibleBitmap(ctx, src, w, h)
    };
    if !copy.is_null() {
        SelectObject(ctx, dst, copy);
        BitBlt(ctx, dst, 0, 0, w, h, src, 0, 0, SRCCOPY);
    }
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
