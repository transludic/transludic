// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// best_format follows Wine's dlls/opengl32/wgl.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Pixel formats and wglSwapBuffers (gdi32's ChoosePixelFormat, DescribePixelFormat,
//! GetPixelFormat, SetPixelFormat and SwapBuffers call these, as Wine's gdi32/opengl.c does).
//!
//! Wine: dlls/opengl32/wgl.c (wglChoosePixelFormat, wglDescribePixelFormat, get_pixel_formats,
//! wglGetPixelFormat, wglSwapBuffers) and dlls/win32u/opengl.c (win32u_wglSetPixelFormat,
//! win32u_wglGetPixelFormat): a window's format is set once (setting the same one again
//! succeeds, another fails), a memory DC's is its own; a handle that isn't a DC, or a DC
//! whose window is gone, is ERROR_INVALID_HANDLE (GetPixelFormat: 0 and
//! ERROR_INVALID_PIXEL_FORMAT).
//!
//! The formats: double-buffered RGBA8 for windows, with a 24-bit depth and 8-bit stencil
//! buffer (what render.rs draws into) and without them (asked for by PFD_DEPTH_DONTCARE).
// provenance: wine-informed dlls/opengl32/wgl.c wglDescribePixelFormat wglGetPixelFormat wglSwapBuffers; best_format() is wine-port (marked there)

use crate::Context;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::ThreadId;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PIXEL_FORMAT: u32 = 2000;

const PFD_SIZE: u32 = 40;
const PFD_DOUBLEBUFFER: u32 = 0x1;
const PFD_STEREO: u32 = 0x2;
const PFD_DRAW_TO_WINDOW: u32 = 0x4;
const PFD_DRAW_TO_BITMAP: u32 = 0x8;
const PFD_SUPPORT_GDI: u32 = 0x10;
const PFD_SUPPORT_OPENGL: u32 = 0x20;
const PFD_DEPTH_DONTCARE: u32 = 0x2000_0000;
const PFD_DOUBLEBUFFER_DONTCARE: u32 = 0x4000_0000;
const PFD_STEREO_DONTCARE: u32 = 0x8000_0000;
const PFD_TYPE_COLORINDEX: u8 = 1;

/// The PIXELFORMATDESCRIPTOR fields ChoosePixelFormat compares.
#[derive(Clone, Copy, Default)]
struct Pfd {
    flags: u32,
    pixel_type: u8,
    color: u8,
    alpha: u8,
    accum: u8,
    depth: u8,
    stencil: u8,
    aux: u8,
}

const fn format(depth: u8, stencil: u8) -> Pfd {
    Pfd {
        flags: PFD_DOUBLEBUFFER | PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL,
        pixel_type: 0, // PFD_TYPE_RGBA
        color: 32,
        alpha: 8,
        accum: 0,
        depth,
        stencil,
        aux: 0,
    }
}

const FORMATS: [Pfd; 2] = [format(24, 8), format(0, 0)];

/// Summary of one pixel format offered by `FORMATS`, for `WGL_ARB_pixel_format`
/// (`opengl32_core::wglChoosePixelFormatARB` / `wglGetPixelFormatAttribivARB`).
#[derive(Clone, Copy)]
pub(crate) struct FormatInfo {
    pub index: i32,
    pub flags: u32,
    pub color: u8,
    pub alpha: u8,
    pub depth: u8,
    pub stencil: u8,
}

pub(crate) fn format_count() -> usize {
    FORMATS.len()
}

pub(crate) fn format_info(index: i32) -> Option<FormatInfo> {
    let i = usize::try_from(index).ok()?.checked_sub(1)?;
    let f = FORMATS.get(i)?;
    Some(FormatInfo {
        index,
        flags: f.flags,
        color: f.color,
        alpha: f.alpha,
        depth: f.depth,
        stencil: f.stencil,
    })
}

/// Formats set on windows (by HWND) and on memory DCs (by HDC).
static SET: Mutex<Option<HashMap<(bool, u32), Surface>>> = Mutex::new(None);

struct Surface {
    index: i32,
    writer: Option<ThreadId>,
    mixed: bool,
}

// A WGL drawable belongs to the window (or memory DC). The GL 1.x front's
// framebuffer, unlike the context state, stays on the host drawing thread.
// Record the first draw per thread and drawable between swaps. The serial is
// just a cache invalidation hint, including for a swap on another thread.
static SWAPS: AtomicU32 = AtomicU32::new(0);
thread_local! {
    static DRAWN: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
}

pub(super) fn note_draw() {
    let dc = super::contexts::DC.get();
    let stamp = (dc, SWAPS.load(Ordering::Relaxed));
    if dc == 0 || DRAWN.get() == stamp {
        return;
    }
    let Some(hwnd) = dc_window(dc) else { return };
    let mut set = SET.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(surface) = set.as_mut().and_then(|m| m.get_mut(&key(dc, hwnd))) {
        let me = std::thread::current().id();
        surface.mixed |= *surface.writer.get_or_insert(me) != me;
        DRAWN.set(stamp);
    }
}

fn check_present(dc: u32, hwnd: u32) {
    SWAPS.fetch_add(1, Ordering::Relaxed);
    let mut set = SET.lock().unwrap_or_else(|e| e.into_inner());
    let Some(surface) = set.as_mut().and_then(|m| m.get_mut(&key(dc, hwnd))) else {
        return;
    };
    let writer = surface.writer.take();
    let mixed = std::mem::take(&mut surface.mixed);
    drop(set);
    if mixed || writer.is_some_and(|id| id != std::thread::current().id()) {
        crate::faked::faked!(
            kind: "differs",
            "opengl32",
            "SwapBuffers on a different thread: pending GL 1.x pixels on the drawing thread are not presented"
        );
    }
}

/// The DC's window (0 for a memory DC), None when it isn't a usable DC.
// provenance: wine-informed dlls/win32u/dce.c NtUserWindowFromDC
pub fn dc_window(hdc: u32) -> Option<u32> {
    let hwnd = crate::gdi32::lock().dc_hwnd(crate::gdi32::HDC::from_raw(hdc))?;
    if hwnd != 0 && !crate::user32::window_exists(hwnd) {
        return None;
    }
    Some(hwnd)
}

/// Where a DC's format is kept: its window's, or its own.
fn key(hdc: u32, hwnd: u32) -> (bool, u32) {
    if hwnd != 0 {
        (true, hwnd)
    } else {
        (false, hdc)
    }
}

fn count() -> i32 {
    FORMATS.len() as i32
}

fn read(ctx: &Context, p: u32) -> Pfd {
    let b = |o: u32| ctx.memory.read::<u8>(p.wrapping_add(o));
    Pfd {
        flags: ctx.memory.read::<u32>(p.wrapping_add(4)),
        pixel_type: b(8),
        color: b(9),
        alpha: b(16),
        accum: b(18),
        depth: b(23),
        stencil: b(24),
        aux: b(25),
    }
}

/// Wine: wgl.c wglDescribePixelFormat: the number of formats, 0 for an invalid DC
/// (ERROR_INVALID_HANDLE), a too small size or an index out of range; a NULL descriptor
/// only counts.
// provenance: wine-informed dlls/opengl32/wgl.c wglDescribePixelFormat
pub fn describe(ctx: &mut Context, hdc: u32, index: i32, size: u32, ppfd: u32) -> i32 {
    if dc_window(hdc).is_none() {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    if ppfd == 0 {
        return count();
    }
    if size < PFD_SIZE {
        return 0;
    }
    let Some(f) = usize::try_from(index)
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| FORMATS.get(i))
    else {
        return 0;
    };
    let mut d = [0u8; PFD_SIZE as usize];
    // nSize, nVersion, dwFlags, iPixelType 0, color bits and the RGBA8 layout (BGRA in
    // memory: red at 16, green at 8, blue at 0, alpha at 24), depth, stencil.
    let fields: [(usize, &[u8]); 14] = [
        (0, &(PFD_SIZE as u16).to_le_bytes()),
        (2, &1u16.to_le_bytes()),
        (4, &f.flags.to_le_bytes()),
        (9, &[f.color]),
        (10, &[8]),
        (11, &[16]),
        (12, &[8]),
        (13, &[8]),
        (14, &[8]),
        (15, &[0]),
        (16, &[f.alpha]),
        (17, &[24]),
        (23, &[f.depth]),
        (24, &[f.stencil]),
    ];
    for (at, bytes) in fields {
        if let Some(dst) = d.get_mut(at..at.saturating_add(bytes.len())) {
            for (o, b) in dst.iter_mut().zip(bytes) {
                *o = *b;
            }
        }
    }
    if !crate::guest::write_bytes(&mut ctx.memory, ppfd, &d) {
        crate::guest::bad_pointer("DescribePixelFormat", ppfd);
        return 0;
    }
    count()
}

/// ChoosePixelFormat: an invalid DC is ERROR_INVALID_HANDLE, a NULL descriptor 0; the format
/// is best_format's.
// provenance: wine-informed dlls/opengl32/wgl.c wglChoosePixelFormat
pub fn choose(ctx: &mut Context, hdc: u32, ppfd: u32) -> i32 {
    if dc_window(hdc).is_none() {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    if ppfd == 0 {
        return 0;
    }
    let want = read(ctx, ppfd);
    if want.flags & PFD_DRAW_TO_BITMAP != 0 {
        // Wine offers bitmap formats for memory DCs (win32u/opengl.c, osmesa / the DIB
        // driver); we draw only to the window, so none of ours has PFD_DRAW_TO_BITMAP.
        crate::faked::faked!(
            "opengl32",
            "ChoosePixelFormat with PFD_DRAW_TO_BITMAP: no bitmap pixel formats (Wine has them for memory DCs)"
        );
    }
    best_format(&want, &FORMATS)
}

// ---- Ported from Wine (LGPL-2.1-or-later): replaceable as a unit.

/// Wine: wgl.c wglChoosePixelFormat, its comparisons as they are (BYTE fields, "best"
/// starting at -1, i.e. 255): the 1-based index of the best of `formats` for `want`, 0 for
/// none.
// SPDX-License-Identifier: LGPL-2.1-or-later (this function only: ported from Wine)
// provenance: wine-port dlls/opengl32/wgl.c wglChoosePixelFormat (LGPL-2.1-or-later)
fn best_format(want: &Pfd, formats: &[Pfd]) -> i32 {
    let want = *want;
    let mut best = Pfd {
        flags: 0,
        pixel_type: 0,
        color: 255,
        alpha: 255,
        accum: 255,
        depth: 255,
        stencil: 255,
        aux: 255,
    };
    let (mut best_format, mut best_db, mut best_stereo) = (0i32, -1i64, -1i64);
    for (i, f) in (1i32..).zip(formats.iter()) {
        if (want.pixel_type == PFD_TYPE_COLORINDEX) != (f.pixel_type == PFD_TYPE_COLORINDEX) {
            continue;
        }
        let missing = |flag: u32| want.flags & flag != 0 && f.flags & flag == 0;
        if missing(PFD_DRAW_TO_BITMAP)
            || missing(PFD_DRAW_TO_WINDOW)
            || missing(PFD_SUPPORT_GDI)
            || missing(PFD_SUPPORT_OPENGL)
        {
            continue;
        }
        let found = 'checks: {
            let want_db = i64::from(want.flags & PFD_DOUBLEBUFFER);
            let f_db = i64::from(f.flags & PFD_DOUBLEBUFFER);
            if want.flags & PFD_DOUBLEBUFFER_DONTCARE == 0 {
                if want_db != best_db && f_db == want_db {
                    break 'checks true;
                }
                if best_db != -1 && f_db != best_db {
                    break 'checks false;
                }
            } else if best_format == 0 {
                break 'checks true;
            }
            let want_st = i64::from(want.flags & PFD_STEREO);
            let f_st = i64::from(f.flags & PFD_STEREO);
            if want.flags & PFD_STEREO_DONTCARE == 0 {
                if want_st != best_stereo && f_st == want_st {
                    break 'checks true;
                }
                if best_stereo != -1 && f_st != best_stereo {
                    break 'checks false;
                }
            } else if best_format == 0 {
                break 'checks true;
            }
            // Each asked-for size: closer is better; a different size than the best's fails.
            let size = |w: u8, f: u8, b: u8| -> Option<bool> {
                if w == 0 {
                    return None;
                }
                if (w > b && f > b) || (f >= w && f < b) {
                    return Some(true);
                }
                if b != f { Some(false) } else { None }
            };
            for (w, fv, bv) in [
                (want.color, f.color, best.color),
                (want.alpha, f.alpha, best.alpha),
                (want.stencil, f.stencil, best.stencil),
            ] {
                if let Some(r) = size(w, fv, bv) {
                    break 'checks r;
                }
            }
            if want.flags & PFD_DEPTH_DONTCARE == 0 {
                if let Some(r) = size(want.depth, f.depth, best.depth) {
                    break 'checks r;
                }
            }
            for (w, fv, bv) in [
                (want.aux, f.aux, best.aux),
                (want.accum, f.accum, best.accum),
            ] {
                if let Some(r) = size(w, fv, bv) {
                    break 'checks r;
                }
            }
            if want.flags & PFD_DEPTH_DONTCARE != 0 {
                break 'checks f.depth < best.depth;
            }
            want.depth == 0 && f.depth > best.depth
        };
        if found {
            best_format = i;
            best = *f;
            best_db = i64::from(f.flags & PFD_DOUBLEBUFFER);
            best_stereo = i64::from(f.flags & PFD_STEREO);
        }
    }
    best_format
}

// ---- End of the Wine port.

/// Wine: win32u opengl.c win32u_wglGetPixelFormat (0 when none is set); an invalid DC is 0
/// with ERROR_INVALID_PIXEL_FORMAT (opengl32 wglGetPixelFormat).
// provenance: wine-informed dlls/win32u/opengl.c win32u_wglGetPixelFormat
pub fn get(hdc: u32) -> i32 {
    let Some(hwnd) = dc_window(hdc) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PIXEL_FORMAT);
        return 0;
    };
    SET.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&key(hdc, hwnd)).map(|s| s.index))
        .unwrap_or(0)
}

/// Wine: win32u opengl.c win32u_wglSetPixelFormat: an index out of range fails; a format
/// already set stays, setting it again succeeds and another fails.
// provenance: wine-informed dlls/win32u/opengl.c win32u_wglSetPixelFormat
pub fn set(hdc: u32, index: i32) -> bool {
    let Some(hwnd) = dc_window(hdc) else {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    if index <= 0 || index > count() {
        return false;
    }
    let mut set = SET.lock().unwrap_or_else(|e| e.into_inner());
    let m = set.get_or_insert_with(HashMap::new);
    m.entry(key(hdc, hwnd))
        .or_insert(Surface {
            index,
            writer: None,
            mixed: false,
        })
        .index
        == index
}

// Wine: dlls/opengl32/wgl.c wglChoosePixelFormat
// provenance: wine-informed dlls/opengl32/wgl.c wglChoosePixelFormat
#[win32_derive::dllexport(nolock)]
pub fn wglChoosePixelFormat(ctx: &mut Context, hdc: u32, ppfd: u32) -> i32 {
    choose(ctx, hdc, ppfd)
}

// Wine: dlls/opengl32/wgl.c wglDescribePixelFormat
// provenance: wine-informed dlls/opengl32/wgl.c wglDescribePixelFormat
#[win32_derive::dllexport(nolock)]
pub fn wglDescribePixelFormat(
    ctx: &mut Context,
    hdc: u32,
    index: i32,
    size: u32,
    ppfd: u32,
) -> i32 {
    describe(ctx, hdc, index, size, ppfd)
}

// Wine: dlls/opengl32/wgl.c wglGetPixelFormat
// provenance: wine-informed dlls/opengl32/wgl.c wglGetPixelFormat
#[win32_derive::dllexport(nolock)]
pub fn wglGetPixelFormat(_ctx: &mut Context, hdc: u32) -> i32 {
    get(hdc)
}

// Wine: dlls/opengl32/thunks.c wglSetPixelFormat (win32u_wglSetPixelFormat)
// provenance: wine-informed dlls/opengl32/wgl.c wglSetPixelFormat
#[win32_derive::dllexport(nolock)]
pub fn wglSetPixelFormat(_ctx: &mut Context, hdc: u32, index: i32, _ppfd: u32) -> bool {
    set(hdc, index)
}

// Wine: dlls/opengl32/wgl.c wglSwapBuffers: an invalid DC fails with ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/opengl32/wgl.c wglSwapBuffers
#[win32_derive::dllexport(nolock)]
pub fn wglSwapBuffers(ctx: &mut Context, hdc: u32) -> bool {
    let Some(hwnd) = dc_window(hdc) else {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    if crate::gl::active() {
        crate::gl::exports::swap_buffers(ctx);
        return true;
    }
    check_present(hdc, hwnd);
    super::swap_buffers(ctx);
    true
}
