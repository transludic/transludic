// provenance: clean Microsoft's GDI+ pages, Wine's dlls/gdiplus/tests/image.c, recorded runs of gdip22.c
//! GdipBitmapLockBits and GdipBitmapUnlockBits. In the bitmap's own format the program gets the
//! pixels themselves; in another format, or in a buffer of its own, a converted copy that is
//! written back if it asked to write.
//!
//! The process heap's functions wait while another thread holds HeapLock, so no lock of ours is
//! held around them: a lock is planned, its block allocated, and then it is made, if the bitmap
//! is still unlocked; a block is freed after the table is let go.

use runtime::{Context, Memory};

use super::format::{self, Palette, Row};
use super::image::{Bitmap, MAX_BYTES, Pixels, row_address};
use super::{INVALID_PARAMETER, NOT_IMPLEMENTED, OK, OUT_OF_MEMORY, WRONG_STATE, pointer};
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

/// The GpRect at `at`; NULL is the whole bitmap. One without a width or a height is an empty
/// lock wherever it is.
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
    let [x, y, width, height] = fields;
    let (width, height) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    if width == 0 || height == 0 {
        return Some(Rect {
            x: 0,
            y: 0,
            width,
            height,
        });
    }
    let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
    let fits = x.checked_add(width)? <= bitmap.width && y.checked_add(height)? <= bitmap.height;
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

#[derive(Clone, Copy)]
enum How {
    Empty,
    Direct,
    Converted,
}

/// What a lock will be, decided before anything is allocated.
#[derive(Clone, Copy)]
struct Plan {
    rect: Rect,
    flags: u32,
    format: u32,
    how: How,
    /// The heap block it needs; 0 for none.
    bytes: u32,
}

/// The checks of a lock, and its size.
fn plan(ctx: &Context, bitmap: &Bitmap, rect: Uptr, flags: u32, format: u32) -> Result<Plan, u32> {
    let rect = rectangle(ctx, rect, bitmap).ok_or(INVALID_PARAMETER)?;
    if matches!(format, format::ARGB_64 | format::PARGB_64) {
        crate::faked::faked!(
            kind: "refused",
            "gdiplus",
            "GdipBitmapLockBits: 64-bit pixel formats"
        );
        return Err(NOT_IMPLEMENTED);
    }
    if !format::supported(format) {
        return Err(INVALID_PARAMETER);
    }
    if bitmap.lock.is_some() {
        return Err(WRONG_STATE);
    }
    let user = flags & USER_INPUT_BUFFER != 0;
    let on_a_byte = rect.x.wrapping_mul(format::bits(format)) & 7 == 0;
    let how = if rect.width == 0 || rect.height == 0 {
        How::Empty
    } else if format == bitmap.format && !user && on_a_byte {
        How::Direct
    } else {
        How::Converted
    };
    let bytes = match (how, &bitmap.pixels) {
        (How::Direct, Pixels::Ours(all)) => u32::try_from(all.len()).map_err(|_| OUT_OF_MEMORY)?,
        (How::Converted, _) if !user => format::stride(rect.width, format)
            .and_then(|stride| stride.checked_mul(rect.height))
            .filter(|&b| b <= MAX_BYTES)
            .ok_or(OUT_OF_MEMORY)?,
        _ => 0,
    };
    Ok(Plan {
        rect,
        flags,
        format,
        how,
        bytes,
    })
}

/// A lock of no pixels: nothing is allocated or copied. In the bitmap's own format the stride is
/// the bitmap's (recorded), else that of the empty rectangle.
fn empty(ctx: &Context, bitmap: &Bitmap, plan: Plan, data: u32) -> Result<Lock, u32> {
    let format = plan.format;
    let stride_of = |width: u32| {
        let stride = format::stride(width, format).and_then(|s| i32::try_from(s).ok());
        stride.ok_or(OUT_OF_MEMORY)
    };
    let (scan0, stride) = if plan.flags & USER_INPUT_BUFFER != 0 {
        // The program's buffer stays named as it was.
        let stride = data.checked_add(8).and_then(|at| super::read_u32(ctx, at));
        let scan0 = data.checked_add(16).and_then(|at| guest::read_ptr(ctx, at));
        let scan0 = scan0.and_then(|p| u32::try_from(p).ok());
        (
            scan0.ok_or(INVALID_PARAMETER)?,
            stride.ok_or(INVALID_PARAMETER)? as i32,
        )
    } else if format != bitmap.format {
        (0, stride_of(plan.rect.width)?)
    } else {
        match bitmap.pixels {
            Pixels::Program { scan0, stride } => (scan0, stride),
            Pixels::Ours(_) => (0, stride_of(bitmap.width)?),
        }
    };
    Ok(Lock {
        rect: plan.rect,
        view: View {
            scan0,
            stride,
            format,
        },
        kind: Kind::Copy {
            heap: None,
            write: false,
        },
    })
}

/// The pixels themselves, for a lock in the bitmap's own format that starts on a byte. A buffer
/// of ours moves into `block`.
fn direct(
    ctx: &mut Context,
    bitmap: &mut Bitmap,
    rect: Rect,
    block: Option<u32>,
) -> Result<Lock, u32> {
    let format = bitmap.format;
    let x = u64::from(rect.x)
        .checked_mul(u64::from(format::bits(format)))
        .and_then(|x| u32::try_from(x >> 3).ok())
        .ok_or(OUT_OF_MEMORY)?;
    let (scan0, stride, kind) = match &bitmap.pixels {
        &Pixels::Program { scan0, stride } => (scan0, stride, Kind::Same),
        Pixels::Ours(all) => {
            let stride = format::stride(bitmap.width, format)
                .and_then(|s| i32::try_from(s).ok())
                .ok_or(OUT_OF_MEMORY)?;
            let block = block.ok_or(OUT_OF_MEMORY)?;
            if !guest::write_user(&mut ctx.memory, block, all) {
                return Err(OUT_OF_MEMORY);
            }
            (block, stride, Kind::Moved(block))
        }
    };
    let first = row_address(scan0, stride, rect.y)
        .and_then(|at| at.checked_add(x))
        .ok_or(OUT_OF_MEMORY)?;
    if let Kind::Moved(block) = kind {
        bitmap.pixels = Pixels::Program {
            scan0: block,
            stride,
        };
    }
    Ok(Lock {
        rect,
        view: View {
            scan0: first,
            stride,
            format,
        },
        kind,
    })
}

/// A converted copy, in `block` or in the program's buffer.
fn converted(
    ctx: &mut Context,
    bitmap: &mut Bitmap,
    plan: Plan,
    data: u32,
    block: Option<u32>,
) -> Result<Lock, u32> {
    let Plan {
        rect,
        flags,
        format,
        ..
    } = plan;
    let user = flags & USER_INPUT_BUFFER != 0;
    let (view, heap) = if user {
        let view = program_buffer(ctx, data, format).ok_or(INVALID_PARAMETER)?;
        (view, None)
    } else {
        let stride = format::stride(rect.width, format)
            .and_then(|s| i32::try_from(s).ok())
            .ok_or(OUT_OF_MEMORY)?;
        let view = View {
            scan0: block.ok_or(OUT_OF_MEMORY)?,
            stride,
            format,
        };
        (view, block)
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

/// End a lock; the heap block that the caller then frees.
fn restore(ctx: &mut Context, bitmap: &mut Bitmap, lock: Lock) -> Option<u32> {
    match lock.kind {
        Kind::Same => None,
        Kind::Moved(block) => {
            let len = format::stride(bitmap.width, bitmap.format)
                .and_then(|s| s.checked_mul(bitmap.height))?;
            let all = guest::user_bytes(&ctx.memory, block, len as usize)?.to_vec();
            bitmap.pixels = Pixels::Ours(all);
            Some(block)
        }
        Kind::Copy { heap, write } => {
            if write {
                transfer(&mut ctx.memory, bitmap, lock.rect, lock.view, true);
            }
            heap
        }
    }
}

/// Make the planned lock and describe it at `data`. If it fails, `block` is the caller's again.
fn install(
    ctx: &mut Context,
    bitmap: &mut Bitmap,
    plan: Plan,
    data: u32,
    block: Option<u32>,
) -> Result<(), u32> {
    // Another thread may have locked it since the plan.
    if bitmap.lock.is_some() {
        return Err(WRONG_STATE);
    }
    let lock = match plan.how {
        How::Empty => empty(ctx, bitmap, plan, data)?,
        How::Direct => direct(ctx, bitmap, plan.rect, block)?,
        How::Converted => converted(ctx, bitmap, plan, data, block)?,
    };
    if !describe(ctx, data, &lock, plan.flags & USER_INPUT_BUFFER != 0) {
        // Nothing of a copy is written back: the program never got it.
        if let Kind::Moved(_) = lock.kind {
            restore(ctx, bitmap, lock);
        }
        return Err(INVALID_PARAMETER);
    }
    bitmap.lock = Some(lock);
    Ok(())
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
    let planned = super::with_image(image, |bitmap| plan(ctx, bitmap, rect, flags, format));
    let plan = match planned.unwrap_or(Err(INVALID_PARAMETER)) {
        Ok(plan) => plan,
        Err(status) => return status,
    };
    let block = if plan.bytes == 0 {
        None
    } else {
        match alloc(ctx, plan.bytes) {
            Some(block) => Some(block),
            None => return OUT_OF_MEMORY,
        }
    };
    let made = super::with_image(image, |bitmap| install(ctx, bitmap, plan, data, block));
    match made.unwrap_or(Err(INVALID_PARAMETER)) {
        Ok(()) => OK,
        Err(status) => {
            if let Some(block) = block {
                free(ctx, block);
            }
            status
        }
    }
}

pub fn unlock(ctx: &mut Context, image: Uptr, data: Uptr) -> u32 {
    if pointer(data).is_none() {
        return INVALID_PARAMETER;
    }
    let ended = super::with_image(image, |bitmap| {
        let lock = bitmap.lock.take()?;
        Some(restore(ctx, bitmap, lock))
    });
    match ended {
        None => INVALID_PARAMETER,
        Some(None) => WRONG_STATE,
        Some(Some(block)) => {
            if let Some(block) = block {
                free(ctx, block);
            }
            OK
        }
    }
}
