// provenance: clean Microsoft's GDI+ flat API pages, Wine's dlls/gdiplus/tests, recorded runs of gdip22.c
//! gdiplus.dll, the part of the GDI+ flat API that loads a picture and draws it, for 32-bit and
//! 64-bit callers.
//!
//! Images and graphics are numbers of one table of ours that knows each one's kind: a call with a
//! freed or foreign number returns InvalidParameter.

#![allow(non_snake_case)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Context;

use crate::Uptr;
use crate::guest;

mod codec;
mod draw;
mod format;
mod hbitmap;
mod image;
mod lock;
mod stream;

use draw::Graphics;
use image::Bitmap;

// GpStatus (gdiplustypes.h, Status).
const OK: u32 = 0;
const GENERIC_ERROR: u32 = 1;
const INVALID_PARAMETER: u32 = 2;
const OUT_OF_MEMORY: u32 = 3;
const INSUFFICIENT_BUFFER: u32 = 5;
const NOT_IMPLEMENTED: u32 = 6;
const WRONG_STATE: u32 = 8;
const UNSUPPORTED_GDIPLUS_VERSION: u32 = 17;

/// The names a program can get with GetProcAddress (the loader's table takes them from here).
/// The two Notification functions are no exports of Windows' DLL: GdiplusStartup hands out their
/// addresses.
pub const EXPORTS: &[&str] = &[
    "GdiplusStartup",
    "GdiplusShutdown",
    "GdipAlloc",
    "GdipFree",
    "GdipCreateBitmapFromScan0",
    "GdipCreateBitmapFromStream",
    "GdipCreateBitmapFromHBITMAP",
    "GdipCloneImage",
    "GdipDisposeImage",
    "GdipGetImageWidth",
    "GdipGetImageHeight",
    "GdipGetImagePixelFormat",
    "GdipGetImagePalette",
    "GdipGetImagePaletteSize",
    "GdipBitmapLockBits",
    "GdipBitmapUnlockBits",
    "GdipGetImageGraphicsContext",
    "GdipCreateFromHDC",
    "GdipDeleteGraphics",
    "GdipSetInterpolationMode",
    "GdipDrawImageI",
    "GdipDrawImageRectI",
    "GdiplusNotificationHook",
    "GdiplusNotificationUnhook",
];

enum Object {
    Image(Box<Bitmap>),
    Graphics(Graphics),
}

struct State {
    /// The tokens that GdiplusShutdown hasn't taken back.
    tokens: BTreeSet<u32>,
    objects: BTreeMap<u32, Object>,
    issued: u32,
}

impl State {
    /// The next number for a token or an object; none is issued twice.
    fn number(&mut self) -> u32 {
        self.issued = self.issued.wrapping_add(8);
        0x6700_0000u32.wrapping_add(self.issued)
    }
}

static STATE: Mutex<State> = Mutex::new(State {
    tokens: BTreeSet::new(),
    objects: BTreeMap::new(),
    issued: 0,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn add(object: Object) -> u32 {
    let mut state = state();
    let handle = state.number();
    state.objects.insert(handle, object);
    handle
}

/// The object a program's handle names; None for a freed or foreign one.
fn object(state: &mut State, handle: Uptr) -> Option<&mut Object> {
    state.objects.get_mut(&u32::try_from(handle.0).ok()?)
}

fn with_image<T>(image: Uptr, f: impl FnOnce(&mut Bitmap) -> T) -> Option<T> {
    match object(&mut state(), image) {
        Some(Object::Image(bitmap)) => Some(f(bitmap)),
        _ => None,
    }
}

/// Take an image out of the table.
fn take_image(image: Uptr) -> Option<Box<Bitmap>> {
    let handle = u32::try_from(image.0).ok()?;
    let mut state = state();
    if !matches!(state.objects.get(&handle), Some(Object::Image(_))) {
        return None;
    }
    match state.objects.remove(&handle)? {
        Object::Image(bitmap) => Some(bitmap),
        Object::Graphics(_) => None,
    }
}

/// A program's pointer that a call needs: None for NULL, and above 4 GB, where no memory is.
fn pointer(p: Uptr) -> Option<u32> {
    u32::try_from(p.0).ok().filter(|&p| p != 0)
}

fn read_u32(ctx: &Context, at: u32) -> Option<u32> {
    guest::user_bytes(&ctx.memory, at, 4)?
        .first_chunk()
        .map(|b| u32::from_le_bytes(*b))
}

/// Make a token and store it at `out`.
fn new_token(ctx: &mut Context, out: u32) -> u32 {
    let token = state().number();
    if !guest::write_ptr(ctx, out, u64::from(token)) {
        return INVALID_PARAMETER;
    }
    state().tokens.insert(token);
    OK
}

fn startup(ctx: &mut Context, token: Uptr, input: Uptr, output: Uptr) -> u32 {
    let (Some(token), Some(input)) = (pointer(token), pointer(input)) else {
        return INVALID_PARAMETER;
    };
    // GdiplusStartupInput: GdiplusVersion, DebugEventCallback, SuppressBackgroundThread,
    // SuppressExternalCodecs; the callback is a pointer.
    let size = guest::ptr_size(ctx);
    let Some(version) = read_u32(ctx, input) else {
        return INVALID_PARAMETER;
    };
    if !(1..=2).contains(&version) {
        return UNSUPPORTED_GDIPLUS_VERSION;
    }
    let Some(suppress) = input
        .checked_add(size.saturating_mul(2))
        .and_then(|at| read_u32(ctx, at))
    else {
        return INVALID_PARAMETER;
    };
    if suppress != 0 {
        // GdiplusStartupOutput: the two functions the program calls around its message loop.
        let Some(output) = pointer(output) else {
            return INVALID_PARAMETER;
        };
        let (Some(hook), Some(unhook), Some(second)) = (
            crate::kernel32::lookup_export("gdiplus", "GdiplusNotificationHook"),
            crate::kernel32::lookup_export("gdiplus", "GdiplusNotificationUnhook"),
            output.checked_add(size),
        ) else {
            crate::faked::faked!(
                "gdiplus",
                "GdiplusStartup: no notification hooks to hand out"
            );
            return GENERIC_ERROR;
        };
        if !guest::write_ptr(ctx, output, u64::from(hook))
            || !guest::write_ptr(ctx, second, u64::from(unhook))
        {
            return INVALID_PARAMETER;
        }
    }
    new_token(ctx, token)
}

/// GdiplusStartup. The statuses for NULL arguments and versions 0, 2 and 4 are recorded.
/// We have no background thread, so a program that suppresses it gets the same GDI+.
/// <https://learn.microsoft.com/en-us/windows/win32/api/gdiplusinit/nf-gdiplusinit-gdiplusstartup>
/// Wine: dlls/gdiplus/tests/graphics.c starts GDI+ this way; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdiplusStartup(ctx: &mut Context, token: Uptr, input: Uptr, output: Uptr) -> u32 {
    startup(ctx, token, input, output)
}

/// GdiplusShutdown. Nothing is freed: what the program still has keeps working, and what
/// was left is logged.
/// Wine: dlls/gdiplus/tests/graphics.c; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdiplusShutdown(ctx: &mut Context, token: Uptr) {
    let _ = ctx;
    let mut state = state();
    let known = u32::try_from(token.0).is_ok_and(|t| state.tokens.remove(&t));
    if !known {
        log::warn!("GdiplusShutdown: no token {:#x}", token.0);
    } else if state.tokens.is_empty() && !state.objects.is_empty() {
        log::warn!("GdiplusShutdown: {} objects left", state.objects.len());
    }
}

/// GdipAlloc: memory of the process heap, also before GdiplusStartup.
/// Wine: dlls/gdiplus/tests/graphicspath.c test_getpathdata; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipAlloc(ctx: &mut Context, size: Uptr) -> Uptr {
    let Ok(size) = u32::try_from(size.0) else {
        return Uptr(0);
    };
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let flags = crate::kernel32::HEAP_FLAGS::empty();
    Uptr(u64::from(crate::kernel32::HeapAlloc(
        ctx, heap, flags, size,
    )))
}

/// GdipFree; NULL is nothing to free.
/// Wine: dlls/gdiplus/tests/graphicspath.c test_getpathdata; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipFree(ctx: &mut Context, ptr: Uptr) {
    if let Some(p) = pointer(ptr) {
        let heap = crate::kernel32::GetProcessHeap(ctx);
        crate::kernel32::HeapFree(ctx, heap, 0u32, crate::Ptr::new(p));
    }
}

/// GdiplusStartupOutput's NotificationHook: a token of its own for the matching Unhook.
/// <https://learn.microsoft.com/en-us/windows/win32/api/gdiplusinit/nf-gdiplusinit-gdiplusstartup>
/// Wine: none of its tests calls it; recorded runs of gdip22.c show that the pointer is set.
#[win32_derive::dllexport]
pub fn GdiplusNotificationHook(ctx: &mut Context, token: Uptr) -> u32 {
    match pointer(token) {
        Some(token) => new_token(ctx, token),
        None => INVALID_PARAMETER,
    }
}

/// GdiplusStartupOutput's NotificationUnhook.
/// <https://learn.microsoft.com/en-us/windows/win32/api/gdiplusinit/nf-gdiplusinit-gdiplusstartup>
/// Wine: none of its tests calls it; recorded runs of gdip22.c show that the pointer is set.
#[win32_derive::dllexport]
pub fn GdiplusNotificationUnhook(ctx: &mut Context, token: Uptr) {
    let _ = ctx;
    if let Ok(token) = u32::try_from(token.0) {
        state().tokens.remove(&token);
    }
}

/// GdipCreateBitmapFromScan0: the checks, their order, and what `*bitmap` then holds are
/// recorded. Formats 0 and 0x12345, which GDI+ does not have, are refused.
/// Wine: dlls/gdiplus/tests/image.c test_Scan0; recorded runs of gdip22.c.
/// faked!: 64-bit pixel formats.
#[win32_derive::dllexport]
pub fn GdipCreateBitmapFromScan0(
    ctx: &mut Context,
    width: i32,
    height: i32,
    stride: i32,
    format: u32,
    scan0: Uptr,
    bitmap: Uptr,
) -> u32 {
    image::from_scan0(ctx, (width, height), stride, format, scan0, bitmap)
}

/// GdipCloneImage: a copy in memory of ours.
/// Wine: dlls/gdiplus/tests/image.c test_GdipCloneImage; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipCloneImage(ctx: &mut Context, image: Uptr, clone: Uptr) -> u32 {
    image::clone(ctx, image, clone)
}

/// GdipDisposeImage; a locked bitmap can be disposed of.
/// Wine: dlls/gdiplus/tests/image.c test_LockBits; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipDisposeImage(ctx: &mut Context, image: Uptr) -> u32 {
    image::dispose(ctx, image)
}

/// GdipGetImageWidth.
/// Wine: dlls/gdiplus/tests/image.c test_rotateflip; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipGetImageWidth(ctx: &mut Context, image: Uptr, width: Uptr) -> u32 {
    image::width(ctx, image, width)
}

/// GdipGetImageHeight.
/// Wine: dlls/gdiplus/tests/image.c test_rotateflip; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipGetImageHeight(ctx: &mut Context, image: Uptr, height: Uptr) -> u32 {
    image::height(ctx, image, height)
}

/// GdipGetImagePixelFormat.
/// Wine: dlls/gdiplus/tests/image.c test_image_format; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipGetImagePixelFormat(ctx: &mut Context, image: Uptr, format: Uptr) -> u32 {
    image::pixel_format(ctx, image, format)
}

/// GdipGetImagePalette.
/// Wine: dlls/gdiplus/tests/image.c test_palette; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipGetImagePalette(ctx: &mut Context, image: Uptr, palette: Uptr, size: i32) -> u32 {
    image::palette(ctx, image, palette, size)
}

/// GdipGetImagePaletteSize.
/// Wine: dlls/gdiplus/tests/image.c test_palette; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipGetImagePaletteSize(ctx: &mut Context, image: Uptr, size: Uptr) -> u32 {
    image::palette_size(ctx, image, size)
}

/// GdipBitmapLockBits; a program's buffer is read only with ImageLockModeRead.
/// Wine: dlls/gdiplus/tests/image.c test_LockBits, test_LockBits_UserBuf; recorded runs of gdip22.c.
/// faked!: 64-bit pixel formats.
#[win32_derive::dllexport]
pub fn GdipBitmapLockBits(
    ctx: &mut Context,
    bitmap: Uptr,
    rect: Uptr,
    flags: u32,
    format: u32,
    data: Uptr,
) -> u32 {
    lock::lock(ctx, bitmap, rect, flags, format, data)
}

/// GdipBitmapUnlockBits: written back only with ImageLockModeWrite.
/// Wine: dlls/gdiplus/tests/image.c test_LockBits, test_LockBits_UserBuf; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipBitmapUnlockBits(ctx: &mut Context, bitmap: Uptr, data: Uptr) -> u32 {
    lock::unlock(ctx, bitmap, data)
}

/// GdipCreateBitmapFromStream: BMP, PNG and JPEG pictures.
/// Wine: dlls/gdiplus/tests/image.c test_multiframegif; recorded runs of gdip22.c.
/// faked!: GIF, ICO, TIFF, WMF and EMF, and compressed BMPs (all NotImplemented).
#[win32_derive::dllexport]
pub fn GdipCreateBitmapFromStream(ctx: &mut Context, stream: Uptr, bitmap: Uptr) -> u32 {
    stream::from_stream(ctx, stream, bitmap)
}

/// GdipCreateBitmapFromHBITMAP: a copy, in the format of the bitmap's depth.
/// Wine: dlls/gdiplus/tests/image.c test_GdipCreateBitmapFromHBITMAP; recorded runs of gdip22.c.
/// faked!: the palette argument is not used.
#[win32_derive::dllexport]
pub fn GdipCreateBitmapFromHBITMAP(ctx: &mut Context, hbm: Uptr, hpal: Uptr, bitmap: Uptr) -> u32 {
    if hpal.0 != 0 {
        crate::faked::faked!(
            kind: "differs",
            "gdiplus",
            "GdipCreateBitmapFromHBITMAP: the HPALETTE is not used"
        );
    }
    hbitmap::from_hbitmap(ctx, hbm, bitmap)
}

/// GdipGetImageGraphicsContext. Indexed bitmaps have one (the test below); 16-bit grey and
/// ARGB1555 have none, as the page says.
/// <https://learn.microsoft.com/en-us/windows/win32/api/gdiplusgraphics/nf-gdiplusgraphics-graphics-graphics(image)>
/// Wine: dlls/gdiplus/tests/graphics.c test_GdipGetNearestColor; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipGetImageGraphicsContext(ctx: &mut Context, image: Uptr, graphics: Uptr) -> u32 {
    draw::from_image(ctx, image, graphics)
}

/// GdipCreateFromHDC.
/// Wine: dlls/gdiplus/tests/graphics.c test_constructor_destructor; recorded runs of gdip22.c.
/// faked!: metafile DCs are refused.
#[win32_derive::dllexport]
pub fn GdipCreateFromHDC(ctx: &mut Context, hdc: Uptr, graphics: Uptr) -> u32 {
    draw::from_hdc(ctx, hdc, graphics)
}

/// GdipDeleteGraphics.
/// Wine: dlls/gdiplus/tests/graphics.c test_constructor_destructor; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipDeleteGraphics(ctx: &mut Context, graphics: Uptr) -> u32 {
    let _ = ctx;
    draw::delete(graphics)
}

/// GdipSetInterpolationMode.
/// Wine: dlls/gdiplus/tests/graphics.c test_get_set_interpolation; recorded runs of gdip22.c.
/// faked!: the high quality modes filter as the plain ones do, without prefiltering.
#[win32_derive::dllexport]
pub fn GdipSetInterpolationMode(ctx: &mut Context, graphics: Uptr, mode: i32) -> u32 {
    let _ = ctx;
    if matches!(mode, 2 | 6 | 7) {
        crate::faked::faked!(
            kind: "differs",
            "gdiplus",
            "GdipSetInterpolationMode: high quality modes without prefiltering"
        );
    }
    draw::set_interpolation(graphics, mode)
}

/// GdipDrawImageI: the picture keeps its size in inches.
/// <https://learn.microsoft.com/en-us/windows/win32/gdiplus/-gdiplus-improving-performance-by-avoiding-automatic-scaling-use>
/// Wine: dlls/gdiplus/tests/image.c test_DrawImage; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipDrawImageI(ctx: &mut Context, graphics: Uptr, image: Uptr, x: i32, y: i32) -> u32 {
    draw::draw(ctx, graphics, image, (x, y), None)
}

/// GdipDrawImageRectI.
/// Wine: none of its tests calls it; recorded runs of gdip22.c.
#[win32_derive::dllexport]
pub fn GdipDrawImageRectI(
    ctx: &mut Context,
    graphics: Uptr,
    image: Uptr,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> u32 {
    draw::draw(ctx, graphics, image, (x, y), Some((width, height)))
}

#[cfg(test)]
mod tests_alpha;
#[cfg(test)]
mod tests_codec;
#[cfg(test)]
mod tests_failing_streams;
#[cfg(test)]
mod tests_hbitmap;
#[cfg(test)]
mod tests_locks;
#[cfg(test)]
mod tests_objects;
#[cfg(test)]
mod tests_pictures;
#[cfg(test)]
mod tests_replay;
