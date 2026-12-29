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

/// Origin of a stand-in handle handed out by LoadIcon/LoadCursor/LoadImage so CopyImage can
/// resolve its PE resource before copying (Wine: dlls/user32/cursoricon.c CURSORICON_Load).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum StandInName {
    Id(u32),
    Name(widestring::U16String),
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct StandIn {
    hinstance: u32,
    name: StandInName,
    is_icon: bool,
    cx: i32,
    cy: i32,
}

struct StandIns {
    by_handle: BTreeMap<u32, StandIn>,
    by_key: BTreeMap<StandIn, u32>,
    next_id: u32,
}

static STANDINS: Mutex<StandIns> = Mutex::new(StandIns {
    by_handle: BTreeMap::new(),
    by_key: BTreeMap::new(),
    next_id: 1,
});

fn standins() -> MutexGuard<'static, StandIns> {
    STANDINS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Allocate or reuse a distinct `0xc_xxxx` stand-in handle keyed by `(hinstance, name, is_icon,
/// cx, cy)` so icons, cursors, different modules, and distinct requested sizes never collide.
pub(crate) fn intern_standin(
    hinstance: u32,
    name: Option<StandInName>,
    is_icon: bool,
    cx: i32,
    cy: i32,
    fallback_addr: u32,
) -> u32 {
    let Some(name) = name else {
        return 0xc_0000 | (fallback_addr & 0xffff);
    };
    let key = StandIn {
        hinstance,
        name,
        is_icon,
        cx: cx.max(0),
        cy: cy.max(0),
    };
    let mut table = standins();
    if let Some(&h) = table.by_key.get(&key) {
        return h;
    }
    for _ in 0..0xffffu32 {
        let id = table.next_id;
        table.next_id = if id >= 0xffff { 1 } else { id.wrapping_add(1) };
        let h = 0xc_0000 | id;
        if !table.by_handle.contains_key(&h) {
            table.by_handle.insert(h, key.clone());
            table.by_key.insert(key, h);
            return h;
        }
    }
    0xc_0000 | (fallback_addr & 0xffff)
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
    if let Some(s) = standins().by_handle.get(&hicon) {
        let (def_w, def_h) = if s.is_icon {
            (
                super::misc::system_metric(11),
                super::misc::system_metric(12),
            )
        } else {
            (
                super::misc::system_metric(13),
                super::misc::system_metric(14),
            )
        };
        return Some((
            if s.cx > 0 { s.cx } else { def_w },
            if s.cy > 0 { s.cy } else { def_h },
        ));
    }
    None
}

/// Bitmaps and dimensions `(mask, color, width, height)` of a real icon created with
/// `CreateIconIndirect` (None for stand-ins or invalid handles).
pub(super) fn icon_bitmaps(hicon: u32) -> Option<(u32, u32, i32, i32)> {
    if hicon == 0 || is_freed(hicon) {
        return None;
    }
    let (mask, color) = {
        let map = icons();
        let icon = map.get(&hicon)?;
        (icon.mask, icon.color)
    };
    if color != 0 {
        let (w, h, _) = bitmap_size(color)?;
        Some((mask, color, w as i32, h as i32))
    } else {
        let (w, h, _) = bitmap_size(mask)?;
        Some((mask, 0, w as i32, (h >> 1) as i32))
    }
}

/// Whether `hicon` is a registered stand-in handle from LoadIcon/LoadCursor/LoadImage.
pub(super) fn is_standin_icon(hicon: u32) -> bool {
    hicon != 0
        && !is_freed(hicon)
        && (standins().by_handle.contains_key(&hicon) || (hicon >> 16) == 0xc)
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
    let mut bmi = Vec::with_capacity(
        40usize
            .saturating_add(color_table.len().saturating_mul(4))
            .saturating_add(12),
    );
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
    // The gdi32 lock ends with this statement: DeleteObject takes it again.
    let dst = match gdi32::lock().objects.get(tmp) {
        Some(gdi32::Object::Bitmap(b)) => Some((b.pixels, b.stride())),
        _ => None,
    };
    let Some((dst_pixels, dst_stride)) = dst else {
        DeleteObject(ctx, tmp);
        return HANDLE::null();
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
#[win32_derive::dllexport(nolock)]
pub fn CreateIconIndirect(ctx: &mut Context, piconinfo: u32) -> u32 {
    // ICONINFO: the bitmaps are 8 bytes each from +16 in a 64-bit program's.
    let [f_icon, x_hot, y_hot, hbm_mask, hbm_color]: [u32; 5] = if ctx.cpu.long_mode() {
        let [f, x, y, _, mask, _, color, _]: [u32; 8] = ctx.memory.read(piconinfo);
        [f, x, y, mask, color]
    } else {
        ctx.memory.read(piconinfo)
    };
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

fn le_u16(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes(s.try_into().ok()?))
}

fn le_u32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes(s.try_into().ok()?))
}

/// Resolve a `LoadIcon`/`LoadCursor`/`LoadImage` stand-in handle from its PE `RT_GROUP_ICON` /
/// `RT_GROUP_CURSOR` and `RT_ICON` / `RT_CURSOR` resources into temporary `(is_icon, hotspot,
/// hbm_mask, hbm_color)` bitmaps. Caller owns and deletes the returned bitmaps.
// Wine: dlls/user32/cursoricon.c CURSORICON_Load, LookupIconIdFromDirectoryEx, create_icon_from_bmi
fn resolve_standin(
    ctx: &mut Context,
    standin: &StandIn,
    target_size: Option<(i32, i32)>,
) -> Option<(bool, [u32; 2], u32, u32)> {
    const RT_CURSOR: u32 = 1;
    const RT_ICON: u32 = 3;
    const RT_GROUP_CURSOR: u32 = 12;
    const RT_GROUP_ICON: u32 = 14;
    const PNG_SIGN: u32 = 0x474e_5089;

    let group_type = if standin.is_icon {
        RT_GROUP_ICON
    } else {
        RT_GROUP_CURSOR
    };
    let entry_type = if standin.is_icon { RT_ICON } else { RT_CURSOR };
    let res_name = match &standin.name {
        StandInName::Id(id) => exe::ResourceName::Id(*id),
        StandInName::Name(w) => exe::ResourceName::Name(w),
    };
    let group_bytes: Vec<u8> = crate::kernel32::lock()
        .find_resource_in(
            ctx,
            standin.hinstance,
            exe::ResourceName::Id(group_type),
            res_name,
        )?
        .to_vec();
    if group_bytes.len() < 6 {
        return None;
    }
    let count = usize::from(le_u16(&group_bytes, 4)?).min(128);
    if count == 0 {
        return None;
    }
    let (want_w, want_h) = target_size.unwrap_or_else(|| {
        (
            if standin.cx > 0 { standin.cx } else { 32 },
            if standin.cy > 0 { standin.cy } else { 32 },
        )
    });
    let mut best: Option<(i32, u16, u16)> = None; // (size_diff, bit_count, resource_id)
    for i in 0..count {
        let base = 6usize.checked_add(i.checked_mul(14)?)?;
        if base.checked_add(14)? > group_bytes.len() {
            break;
        }
        let (ew, eh) = if standin.is_icon {
            let bw = *group_bytes.get(base)?;
            let bh = *group_bytes.get(base.checked_add(1)?)?;
            (
                if bw == 0 { 256i32 } else { i32::from(bw) },
                if bh == 0 { 256i32 } else { i32::from(bh) },
            )
        } else {
            let cw = i32::from(le_u16(&group_bytes, base)?);
            let ch = i32::from(le_u16(&group_bytes, base.checked_add(2)?)?) >> 1;
            (cw.max(1), ch.max(1))
        };
        let bpp = le_u16(&group_bytes, base.checked_add(6)?)?;
        let id = le_u16(&group_bytes, base.checked_add(12)?)?;
        let diff = ew
            .saturating_sub(want_w)
            .saturating_abs()
            .saturating_add(eh.saturating_sub(want_h).saturating_abs());
        let better = match best {
            None => true,
            Some((bd, bb, _)) => diff < bd || (diff == bd && bpp > bb),
        };
        if better {
            best = Some((diff, bpp, id));
        }
    }
    let (_, _, icon_id) = best?;
    let raw: Vec<u8> = crate::kernel32::lock()
        .find_resource_in(
            ctx,
            standin.hinstance,
            exe::ResourceName::Id(entry_type),
            exe::ResourceName::Id(u32::from(icon_id)),
        )?
        .to_vec();
    let (dib, hotspot_opt) = if standin.is_icon {
        (raw.as_slice(), None)
    } else {
        let xh = u32::from(le_u16(&raw, 0)?);
        let yh = u32::from(le_u16(&raw, 2)?);
        (raw.get(4..)?, Some([xh, yh]))
    };
    let bi_size = le_u32(dib, 0)?;
    if bi_size == PNG_SIGN {
        crate::faked::faked!(
            "user32",
            "copy_icon_or_cursor_sized: PNG icon resource not decoded"
        );
        return None;
    }
    if bi_size != 40 || dib.len() < 40 {
        return None;
    }
    let w = le_u32(dib, 4)? as i32;
    let total_h = le_u32(dib, 8)? as i32;
    let bpp = le_u16(dib, 14)?;
    let compression = le_u32(dib, 16)?;
    let clr_used = le_u32(dib, 32)?;
    if compression != 0 || w <= 0 || w > 1024 || total_h < 2 || total_h > 2048 {
        return None;
    }
    if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    let h = total_h >> 1;
    let palette_entries: usize = if bpp <= 8 {
        if clr_used != 0 {
            (clr_used as usize).min(256)
        } else {
            1usize << bpp
        }
    } else {
        0
    };
    let table_bytes = palette_entries.checked_mul(4)?;
    let xor_off = 40usize.checked_add(table_bytes)?;
    let xor_stride = ((w as usize)
        .checked_mul(usize::from(bpp))?
        .checked_add(31)?
        >> 5)
        .checked_mul(4)?;
    let xor_size = xor_stride.checked_mul(h as usize)?;
    let xor_bytes = dib.get(xor_off..xor_off.checked_add(xor_size)?)?;

    // Build color bitmap from the DIB header (height halved) + palette + XOR pixels.
    let mut bmi = dib.get(..xor_off)?.to_vec();
    for (d, &s) in bmi
        .get_mut(8..12)?
        .iter_mut()
        .zip(&(h as u32).to_le_bytes())
    {
        *d = s;
    }
    let mut bits_ptr = 0u32;
    let hbm_color = super::controls::with_guest_bytes(ctx, &bmi, |ctx, bmi_addr| {
        super::controls::with_guest_bytes(ctx, &[0u8; 8], |ctx, ppv_addr| {
            // 8 bytes: a 64-bit program's CreateDIBSection writes a whole pointer.
            let bmp = gdi32::CreateDIBSection(
                ctx,
                HDC::null(),
                crate::Ptr::new(bmi_addr),
                0,
                crate::Ptr::new(ppv_addr),
                0,
                0,
            );
            bits_ptr = crate::guest::bytes(&ctx.memory, ppv_addr, 4)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map(u32::from_le_bytes)
                .unwrap_or(0);
            bmp.to_raw()
        })
    });
    if hbm_color == 0 || bits_ptr == 0 {
        if hbm_color != 0 {
            DeleteObject(ctx, HANDLE::from_raw(hbm_color));
        }
        return None;
    }
    crate::guest::write_bytes(&mut ctx.memory, bits_ptr, xor_bytes);

    // Build 1bpp top-down mask bitmap from the bottom-up AND plane (default all-opaque if short).
    let and_off = xor_off.checked_add(xor_size)?;
    let and_src_stride = ((w as usize).checked_add(31)? >> 5).checked_mul(4)?;
    let and_dst_stride = ((w as usize).checked_add(15)? >> 4).checked_mul(2)?;
    let mut mask_top_down = vec![0u8; and_dst_stride.checked_mul(h as usize)?];
    if let Some(and_src) =
        dib.get(and_off..and_off.checked_add(and_src_stride.checked_mul(h as usize)?)?)
    {
        let copy_len = and_dst_stride.min(and_src_stride);
        for y in 0..(h as usize) {
            let src_row = (h as usize).saturating_sub(1).saturating_sub(y);
            let s_off = src_row.saturating_mul(and_src_stride);
            let d_off = y.saturating_mul(and_dst_stride);
            if let (Some(src), Some(dst)) = (
                and_src.get(s_off..s_off.saturating_add(copy_len)),
                mask_top_down.get_mut(d_off..d_off.saturating_add(copy_len)),
            ) {
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d = s;
                }
            }
        }
    }
    let hbm_mask = if let Some(buf) = u32::try_from(mask_top_down.len()).ok().and_then(|n| {
        crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, n)
    }) {
        crate::guest::write_bytes(&mut ctx.memory, buf, &mask_top_down);
        let m = CreateBitmap(ctx, w, h, 1, 1, buf).to_raw();
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, buf);
        m
    } else {
        CreateBitmap(ctx, w, h, 1, 1, 0).to_raw()
    };
    if hbm_mask == 0 {
        DeleteObject(ctx, HANDLE::from_raw(hbm_color));
        return None;
    }
    let hotspot = hotspot_opt.unwrap_or([(w >> 1) as u32, (h >> 1) as u32]);
    Some((standin.is_icon, hotspot, hbm_mask, hbm_color))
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
    // Looked up in a statement of its own: making the icon runs without the table's lock.
    let standin = match found {
        Some(_) => None,
        None => standins().by_handle.get(&h_icon).cloned(),
    };
    let (is_icon, hotspot, mask, color, owns_source) = if let Some(icon) = found {
        (icon.0, icon.1, icon.2, icon.3, false)
    } else if let Some(standin) = standin {
        if let Some((is_icon, hotspot, mask, color)) = resolve_standin(ctx, &standin, target_size) {
            (is_icon, hotspot, mask, color, true)
        } else {
            crate::faked::faked!(
                "user32",
                "copy_icon_or_cursor_sized: stand-in icon/cursor has no decodable PE resource; creating blank placeholder"
            );
            let (w, h) = target_size.unwrap_or_else(|| {
                (
                    if standin.cx > 0 { standin.cx } else { 32 },
                    if standin.cy > 0 { standin.cy } else { 32 },
                )
            });
            return if standin.is_icon || fallback_is_icon {
                create_icon(ctx, w, h, 1, 1, 0, 0)
            } else {
                create_cursor(ctx, w >> 1, h >> 1, w, h, 0, 0)
            };
        }
    } else {
        crate::kernel32::set_last_error(ERROR_INVALID_CURSOR_HANDLE);
        return 0;
    };
    let cleanup = |ctx: &mut Context| {
        if owns_source {
            if mask != 0 {
                DeleteObject(ctx, HANDLE::from_raw(mask));
            }
            if color != 0 {
                DeleteObject(ctx, HANDLE::from_raw(color));
            }
        }
    };
    let Some((tw, th)) = target_size else {
        let new_mask = copy_bitmap(ctx, mask);
        let new_color = copy_bitmap(ctx, color);
        cleanup(ctx);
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
        cleanup(ctx);
        crate::kernel32::set_last_error(ERROR_INVALID_CURSOR_HANDLE);
        return 0;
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
    cleanup(ctx);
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

/// Wine: dlls/user32/cursoricon.c CopyIcon: duplicates an icon or cursor handle with its
/// original dimensions and type. Handles both CreateIconIndirect icons and LoadIcon/LoadCursor
/// stand-in handles, and LoadCursorFromFile's (Wine run of the probe smaller.c: a new cursor).
// provenance: wine-informed dlls/user32/cursoricon.c CopyIcon
#[win32_derive::dllexport]
pub fn CopyIcon(ctx: &mut Context, hIcon: u32) -> u32 {
    const IMAGE_ICON: u32 = 1;
    const IMAGE_CURSOR: u32 = 2;
    if hIcon == 0 || is_freed(hIcon) {
        crate::kernel32::set_last_error(ERROR_INVALID_CURSOR_HANDLE);
        return 0;
    }
    if let Some(copy) = super::cursor_file::copy(hIcon) {
        return copy;
    }
    let is_icon = if let Some(icon) = icons().get(&hIcon) {
        icon.is_icon
    } else if let Some(standin) = standins().by_handle.get(&hIcon) {
        standin.is_icon
    } else {
        crate::kernel32::set_last_error(ERROR_INVALID_CURSOR_HANDLE);
        return 0;
    };
    CopyImage(
        ctx,
        hIcon,
        if is_icon { IMAGE_ICON } else { IMAGE_CURSOR },
        0,
        0,
        0,
    )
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
            let mut tmp_src = HANDLE::null();
            let mut old_src = SelectObject(ctx, src_dc, HANDLE::from_raw(hImage));
            if old_src.is_null() {
                tmp_src = decode_bitmap_to_32bpp(ctx, hImage);
                if !tmp_src.is_null() {
                    old_src = SelectObject(ctx, src_dc, tmp_src);
                }
                if old_src.is_null() {
                    if !tmp_src.is_null() {
                        DeleteObject(ctx, tmp_src);
                    }
                    DeleteDC(ctx, src_dc);
                    DeleteDC(ctx, dst_dc);
                    return 0;
                }
            }
            // Wine: dlls/user32/cursoricon.c CopyImage: LR_MONOCHROME is ignored when
            // LR_CREATEDIBSECTION is present.
            let mut dst = if want_dib {
                create_dib_for_copy(ctx, dst_dc, w, h, bpp, masks, &palette)
            } else if fuFlags & LR_MONOCHROME != 0 || bpp == 1 {
                CreateBitmap(ctx, w, h, 1, 1, 0)
            } else {
                CreateCompatibleBitmap(ctx, src_dc, w, h)
            };
            if !dst.is_null() {
                let old_dst = SelectObject(ctx, dst_dc, dst);
                if old_dst.is_null() {
                    DeleteObject(ctx, dst);
                    dst = HANDLE::null();
                } else {
                    let ok = if w == sw as i32 && h == sh as i32 {
                        BitBlt(ctx, dst_dc, 0, 0, w, h, src_dc, 0, 0, SRCCOPY)
                    } else {
                        StretchBlt(
                            ctx, dst_dc, 0, 0, w, h, src_dc, 0, 0, sw as i32, sh as i32, SRCCOPY,
                        )
                    };
                    SelectObject(ctx, dst_dc, old_dst);
                    if !ok {
                        DeleteObject(ctx, dst);
                        dst = HANDLE::null();
                    }
                }
            }
            SelectObject(ctx, src_dc, old_src);
            if !tmp_src.is_null() {
                DeleteObject(ctx, tmp_src);
            }
            DeleteDC(ctx, src_dc);
            DeleteDC(ctx, dst_dc);
            if !dst.is_null() && fuFlags & LR_COPYDELETEORG != 0 {
                DeleteObject(ctx, HANDLE::from_raw(hImage));
            }
            dst.to_raw()
        }
        IMAGE_ICON | IMAGE_CURSOR => {
            let Some((orig_w, orig_h)) = icon_size(hImage) else {
                if super::cursor_file::is_file_cursor(hImage) {
                    crate::faked::faked!(
                        "user32",
                        "CopyImage: no copy of a cursor from LoadCursorFromFile (NULL, ERROR_INVALID_CURSOR_HANDLE)"
                    );
                }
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
    const IDI_APPLICATION: u32 = 32512;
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
                let def = super::LoadIconW(ctx, 0, crate::Ptr::new(IDI_APPLICATION));
                copy_icon_sized(ctx, def, Some((big_w, big_h)))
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
            let src = if src != 0 {
                src
            } else {
                super::LoadIconW(ctx, 0, crate::Ptr::new(IDI_APPLICATION))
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
#[win32_derive::dllexport(nolock)]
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
    if ctx.cpu.long_mode() {
        ctx.memory.write(piconinfo, [is_icon as u32, x, y]);
        ctx.memory
            .write(piconinfo.wrapping_add(16), [hbm_mask, 0, hbm_color, 0]);
    } else {
        ctx.memory
            .write(piconinfo, [is_icon as u32, x, y, hbm_mask, hbm_color]);
    }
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
