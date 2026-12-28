// provenance: clean Microsoft's GDI+ pages, Wine's dlls/gdiplus/tests/image.c, recorded runs of gdip22.c
//! GdipBitmapLockBits and GdipBitmapUnlockBits. In the bitmap's own format the program gets the
//! pixels themselves; in another format, or in a buffer of its own, a converted copy that is
//! written back if it asked to write.

use runtime::{Context, Memory};

use super::format::{self, Palette, Row};
use super::image::{Bitmap, MAX_BYTES, Pixels, row_address};
use super::{INVALID_PARAMETER, NOT_IMPLEMENTED, OK, OUT_OF_MEMORY, Object, WRONG_STATE, pointer};
use crate::Uptr;
use crate::guest;

// ImageLockMode (gdiplusimaging.h).
const READ: u32 = 1;
const WRITE: u32 = 2;
const USER_INPUT_BUFFER: u32 = 4;

#[derive(Clone, Copy)]
struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// What the program was given: row 0 of the rectangle, from one row to the next, and the format.
#[derive(Clone, Copy)]
struct View {
    scan0: u32,
    stride: i32,
    format: u32,
}

#[derive(Clone, Copy)]
enum Kind {
    /// The bitmap's pixels in the program's own memory.
    Same,
    /// Our buffer, moved into this heap block while locked.
    Moved(u32),
    /// A converted copy; `heap` is ours to free, None the program's buffer.
    Copy { heap: Option<u32>, write: bool },
}

#[derive(Clone, Copy)]
pub struct Lock {
    rect: Rect,
    view: View,
    kind: Kind,
}

fn alloc(ctx: &mut Context, bytes: u32) -> Option<u32> {
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let flags = crate::kernel32::HEAP_FLAGS::empty();
    let p = crate::kernel32::HeapAlloc(ctx, heap, flags, bytes);
    if p == 0 {
        return None;
    }
    guest::fill(&mut ctx.memory, p, bytes as usize, 0).then_some(p)
}

fn free(ctx: &mut Context, p: u32) {
    let heap = crate::kernel32::GetProcessHeap(ctx);
    crate::kernel32::HeapFree(ctx, heap, 0u32, crate::Ptr::new(p));
}

impl Lock {
    /// Give back the heap block, when the bitmap is disposed while locked.
    pub fn free(self, ctx: &mut Context) {
        match self.kind {
            Kind::Moved(p) | Kind::Copy { heap: Some(p), .. } => free(ctx, p),
            Kind::Same | Kind::Copy { heap: None, .. } => {}
        }
    }
}

/// The palette that pixels of `format` mean: the bitmap's own if it has one.
fn palette_for(bitmap: &Bitmap, format: u32) -> Palette {
    if format::indexed(bitmap.format) {
        bitmap.palette.clone()
    } else {
        format::default_palette(format)
    }
}

/// Copy the rectangle between the bitmap and the view: into the view, or with `back` out of it.
fn transfer(mem: &mut Memory, bitmap: &mut Bitmap, rect: Rect, view: View, back: bool) {
    let palette = palette_for(bitmap, view.format);
    let Some(len) = format::row_bytes(rect.width, view.format) else {
        return;
    };
    for row in 0..rect.height {
        let Some(at) = row_address(view.scan0, view.stride, row) else {
            continue;
        };
        let y = rect.y.saturating_add(row);
        let (Some(mut ours), Some(theirs)) = (
            bitmap.read_row(mem, y),
            guest::user_bytes(mem, at, len as usize).map(<[u8]>::to_vec),
        ) else {
            continue;
        };
        let (x, count) = (rect.x as usize, rect.width as usize);
        if back {
            let from = Row {
                bytes: &theirs,
                format: view.format,
                palette: &palette,
            };
            format::convert(
                &from,
                0,
                &mut ours,
                bitmap.format,
                &bitmap.palette,
                x,
                count,
            );
            bitmap.write_row(mem, y, &ours);
        } else {
            let mut theirs = theirs;
            let from = Row {
                bytes: &ours,
                format: bitmap.format,
                palette: &bitmap.palette,
            };
            format::convert(&from, x, &mut theirs, view.format, &palette, 0, count);
            guest::write_user(mem, at, &theirs);
        }
    }
}

/// The GpRect at `at`; NULL and a rectangle of zeros are the whole bitmap.
fn rectangle(ctx: &Context, at: Uptr, bitmap: &Bitmap) -> Option<Rect> {
    let whole = Rect {
        x: 0,
        y: 0,
        width: bitmap.width,
        height: bitmap.height,
    };
    if at.0 == 0 {
        return Some(whole);
    }
    let at = pointer(at)?;
    let mut fields = [0i32; 4];
    for (i, field) in (0u32..).zip(fields.iter_mut()) {
        *field = super::read_u32(ctx, at.checked_add(i.saturating_mul(4))?)? as i32;
    }
    if fields == [0; 4] {
        return Some(whole);
    }
    let [x, y, width, height] = fields;
    let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
    let (width, height) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    let fits = width > 0
        && height > 0
        && x.checked_add(width)? <= bitmap.width
        && y.checked_add(height)? <= bitmap.height;
    fits.then_some(Rect {
        x,
        y,
        width,
        height,
    })
}

/// The buffer BitmapData names: its Scan0 and Stride.
fn program_buffer(ctx: &Context, data: u32, format: u32) -> Option<View> {
    let stride = super::read_u32(ctx, data.checked_add(8)?)? as i32;
    let scan0 = guest::read_ptr(ctx, data.checked_add(16)?)?;
    let scan0 = u32::try_from(scan0).ok().filter(|&p| p != 0)?;
    Some(View {
        scan0,
        stride,
        format,
    })
}

/// Width, Height, Stride, PixelFormat, Scan0, Reserved.
fn describe(ctx: &mut Context, data: u32, lock: &Lock, user: bool) -> bool {
    let words = [
        lock.rect.width,
        lock.rect.height,
        lock.view.stride as u32,
        lock.view.format,
    ];
    let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
    let size = guest::ptr_size(ctx);
    let (Some(scan0), Some(reserved)) = (
        data.checked_add(16),
        data.checked_add(16u32.saturating_add(size)),
    ) else {
        return false;
    };
    guest::write_user(&mut ctx.memory, data, &bytes)
        && guest::write_ptr(ctx, scan0, u64::from(lock.view.scan0))
        && (user || guest::write_ptr(ctx, reserved, 0))
}

/// The pixels themselves, for a lock in the bitmap's own format that starts on a byte.
fn direct(ctx: &mut Context, bitmap: &mut Bitmap, rect: Rect) -> Option<Lock> {
    let x = u64::from(rect.x).checked_mul(u64::from(format::bits(bitmap.format)))?;
    let x = u32::try_from(x >> 3).ok()?;
    let format = bitmap.format;
    let (scan0, stride, kind) = match &bitmap.pixels {
        &Pixels::Program { scan0, stride } => (scan0, stride, Kind::Same),
        Pixels::Ours(all) => {
            let stride = i32::try_from(format::stride(bitmap.width, format)?).ok()?;
            let bytes = u32::try_from(all.len()).ok()?;
            let block = alloc(ctx, bytes)?;
            if !guest::write_user(&mut ctx.memory, block, all) {
                free(ctx, block);
                return None;
            }
            bitmap.pixels = Pixels::Program {
                scan0: block,
                stride,
            };
            (block, stride, Kind::Moved(block))
        }
    };
    let scan0 = row_address(scan0, stride, rect.y)?.checked_add(x)?;
    Some(Lock {
        rect,
        view: View {
            scan0,
            stride,
            format,
        },
        kind,
    })
}

/// A converted copy, in a heap block of ours or in the program's buffer.
fn converted(
    ctx: &mut Context,
    bitmap: &mut Bitmap,
    rect: Rect,
    flags: u32,
    format: u32,
    data: u32,
) -> Result<Lock, u32> {
    let user = flags & USER_INPUT_BUFFER != 0;
    let (view, heap) = if user {
        let view = program_buffer(ctx, data, format).ok_or(INVALID_PARAMETER)?;
        (view, None)
    } else {
        let stride = format::stride(rect.width, format).ok_or(OUT_OF_MEMORY)?;
        let bytes = stride
            .checked_mul(rect.height)
            .filter(|&b| b <= MAX_BYTES)
            .ok_or(OUT_OF_MEMORY)?;
        let block = alloc(ctx, bytes).ok_or(OUT_OF_MEMORY)?;
        let view = View {
            scan0: block,
            stride: i32::try_from(stride).map_err(|_| OUT_OF_MEMORY)?,
            format,
        };
        (view, Some(block))
    };
    if !user || flags & READ != 0 {
        transfer(&mut ctx.memory, bitmap, rect, view, false);
    }
    Ok(Lock {
        rect,
        view,
        kind: Kind::Copy {
            heap,
            write: flags & WRITE != 0,
        },
    })
}

fn restore(ctx: &mut Context, bitmap: &mut Bitmap, lock: Lock) {
    match lock.kind {
        Kind::Same => {}
        Kind::Moved(block) => {
            let len = format::stride(bitmap.width, bitmap.format)
                .and_then(|s| s.checked_mul(bitmap.height));
            if let Some(all) = len.and_then(|len| {
                guest::user_bytes(&ctx.memory, block, len as usize).map(<[u8]>::to_vec)
            }) {
                bitmap.pixels = Pixels::Ours(all);
                free(ctx, block);
            }
        }
        Kind::Copy { write, .. } => {
            if write {
                transfer(&mut ctx.memory, bitmap, lock.rect, lock.view, true);
            }
            lock.free(ctx);
        }
    }
}

fn lock_bitmap(
    ctx: &mut Context,
    bitmap: &mut Bitmap,
    rect: Uptr,
    flags: u32,
    format: u32,
    data: u32,
) -> u32 {
    let Some(rect) = rectangle(ctx, rect, bitmap) else {
        return INVALID_PARAMETER;
    };
    if matches!(format, format::ARGB_64 | format::PARGB_64) {
        crate::faked::faked!(
            kind: "refused",
            "gdiplus",
            "GdipBitmapLockBits: 64-bit pixel formats"
        );
        return NOT_IMPLEMENTED;
    }
    if !format::supported(format) {
        return INVALID_PARAMETER;
    }
    if bitmap.lock.is_some() {
        return WRONG_STATE;
    }
    let user = flags & USER_INPUT_BUFFER != 0;
    let on_a_byte = rect.x.wrapping_mul(format::bits(format)) & 7 == 0;
    let lock = if format == bitmap.format && !user && on_a_byte {
        match direct(ctx, bitmap, rect) {
            Some(lock) => lock,
            None => return OUT_OF_MEMORY,
        }
    } else {
        match converted(ctx, bitmap, rect, flags, format, data) {
            Ok(lock) => lock,
            Err(status) => return status,
        }
    };
    if !describe(ctx, data, &lock, user) {
        restore(ctx, bitmap, lock);
        return INVALID_PARAMETER;
    }
    bitmap.lock = Some(lock);
    OK
}

pub fn lock(
    ctx: &mut Context,
    image: Uptr,
    rect: Uptr,
    flags: u32,
    format: u32,
    data: Uptr,
) -> u32 {
    let Some(data) = pointer(data) else {
        return INVALID_PARAMETER;
    };
    let mut state = super::state();
    match super::object(&mut state, image) {
        Some(Object::Image(bitmap)) => lock_bitmap(ctx, bitmap, rect, flags, format, data),
        _ => INVALID_PARAMETER,
    }
}

pub fn unlock(ctx: &mut Context, image: Uptr, data: Uptr) -> u32 {
    if pointer(data).is_none() {
        return INVALID_PARAMETER;
    }
    let mut state = super::state();
    let Some(Object::Image(bitmap)) = super::object(&mut state, image) else {
        return INVALID_PARAMETER;
    };
    match bitmap.lock.take() {
        Some(lock) => {
            restore(ctx, bitmap, lock);
            OK
        }
        None => WRONG_STATE,
    }
}
