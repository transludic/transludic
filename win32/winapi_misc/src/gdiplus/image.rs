// provenance: clean Microsoft's GDI+ pages, Wine's dlls/gdiplus/tests, recorded runs of gdip22.c
//! A bitmap, and the Image functions on it. Its pixels are either a buffer of ours, which no
//! program address reaches, or the program's own memory: what CreateBitmapFromScan0 was given,
//! or a heap block for as long as LockBits hands out the bitmap's own format.

use runtime::{Context, Memory};

use super::format::{self, Palette};
use super::lock::Lock;
use super::{
    INSUFFICIENT_BUFFER, INVALID_PARAMETER, NOT_IMPLEMENTED, OK, OUT_OF_MEMORY, Object, pointer,
};
use crate::Uptr;
use crate::guest;

/// The most bytes of pixels that one bitmap may take.
pub const MAX_BYTES: u32 = 256 << 20;

pub enum Pixels {
    Ours(Vec<u8>),
    Program { scan0: u32, stride: i32 },
}

pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub pixels: Pixels,
    pub palette: Palette,
    /// Dots per inch, across and down.
    pub dpi: (f32, f32),
    pub lock: Option<Lock>,
}

/// Where row `y` of rows `stride` apart starts.
pub fn row_address(scan0: u32, stride: i32, y: u32) -> Option<u32> {
    let offset = i64::from(y).checked_mul(i64::from(stride))?;
    u32::try_from(i64::from(scan0).checked_add(offset)?).ok()
}

/// A vector of `len` zeros; None if the host has no memory for it.
pub fn zeros(len: usize) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).ok()?;
    v.resize(len, 0);
    Some(v)
}

impl Bitmap {
    /// A bitmap of our own memory, all zero. None if it is over `MAX_BYTES`.
    pub fn new(width: u32, height: u32, format: u32) -> Option<Bitmap> {
        let bytes = format::stride(width, format)?.checked_mul(height)?;
        if bytes > MAX_BYTES {
            return None;
        }
        Some(Bitmap {
            width,
            height,
            format,
            pixels: Pixels::Ours(zeros(bytes as usize)?),
            palette: format::default_palette(format),
            dpi: (96.0, 96.0),
            lock: None,
        })
    }

    /// Where row `y` is in our buffer, and how long it is.
    fn own_row(&self, y: u32) -> Option<std::ops::Range<usize>> {
        let len = format::row_bytes(self.width, self.format)? as usize;
        let start = format::stride(self.width, self.format)?.checked_mul(y)? as usize;
        Some(start..start.checked_add(len)?)
    }

    /// Row `y`; None if there is no such row or the program's memory isn't there.
    pub fn read_row(&self, mem: &Memory, y: u32) -> Option<Vec<u8>> {
        if y >= self.height {
            return None;
        }
        match &self.pixels {
            Pixels::Ours(all) => all.get(self.own_row(y)?).map(<[u8]>::to_vec),
            &Pixels::Program { scan0, stride } => {
                let len = format::row_bytes(self.width, self.format)? as usize;
                let at = row_address(scan0, stride, y)?;
                guest::user_bytes(mem, at, len).map(<[u8]>::to_vec)
            }
        }
    }

    /// Store `row`, as `read_row` gave it, at row `y`.
    pub fn write_row(&mut self, mem: &mut Memory, y: u32, row: &[u8]) -> bool {
        if y >= self.height {
            return false;
        }
        let range = self.own_row(y);
        match &mut self.pixels {
            Pixels::Ours(all) => {
                let Some(to) = range.and_then(|r| all.get_mut(r)) else {
                    return false;
                };
                for (to, from) in to.iter_mut().zip(row) {
                    *to = *from;
                }
                true
            }
            &mut Pixels::Program { scan0, stride } => {
                row_address(scan0, stride, y).is_some_and(|at| guest::write_user(mem, at, row))
            }
        }
    }

    /// A row's pixels as straight ARGB.
    pub fn argb_row(&self, mem: &Memory, y: u32) -> Option<Vec<u32>> {
        let bytes = self.read_row(mem, y)?;
        let row = format::Row {
            bytes: &bytes,
            format: self.format,
            palette: &self.palette,
        };
        Some((0..self.width as usize).map(|x| row.argb(x)).collect())
    }
}

/// Store the handle of a new object at `out`; drop the object if that can't be done.
pub(super) fn hand_out(ctx: &mut Context, out: u32, object: Object) -> u32 {
    let handle = super::add(object);
    if !guest::write_ptr(ctx, out, u64::from(handle)) {
        super::state().objects.remove(&handle);
        return INVALID_PARAMETER;
    }
    OK
}

fn write_u32(ctx: &mut Context, at: Uptr, value: u32) -> u32 {
    let Some(at) = pointer(at) else {
        return INVALID_PARAMETER;
    };
    if guest::write_user(&mut ctx.memory, at, &value.to_le_bytes()) {
        OK
    } else {
        INVALID_PARAMETER
    }
}

/// The order of the checks, and which of them leave `*out` alone, are the recorded rows.
pub fn from_scan0(
    ctx: &mut Context,
    (width, height): (i32, i32),
    stride: i32,
    format: u32,
    scan0: Uptr,
    out: Uptr,
) -> u32 {
    let Some(out) = pointer(out) else {
        return INVALID_PARAMETER;
    };
    if scan0.0 != 0 && stride == 0 {
        return INVALID_PARAMETER;
    }
    if !guest::write_ptr(ctx, out, 0) || width <= 0 || height <= 0 {
        return INVALID_PARAMETER;
    }
    if scan0.0 != 0 && stride & 3 != 0 {
        return INVALID_PARAMETER;
    }
    if matches!(format, format::ARGB_64 | format::PARGB_64) {
        crate::faked::faked!(
            kind: "refused",
            "gdiplus",
            "GdipCreateBitmapFromScan0: 64-bit pixel formats"
        );
        return NOT_IMPLEMENTED;
    }
    if !format::supported(format) {
        return INVALID_PARAMETER;
    }
    let (width, height) = (width.unsigned_abs(), height.unsigned_abs());
    let bitmap = if scan0.0 == 0 {
        Bitmap::new(width, height, format)
    } else {
        let Some(scan0) = pointer(scan0) else {
            return INVALID_PARAMETER;
        };
        // The program's memory: only the sizes are bounded, as for a bitmap of ours.
        format::stride(width, format)
            .and_then(|s| s.checked_mul(height))
            .filter(|&bytes| bytes <= MAX_BYTES)
            .map(|_| Bitmap {
                width,
                height,
                format,
                pixels: Pixels::Program { scan0, stride },
                palette: format::default_palette(format),
                dpi: (96.0, 96.0),
                lock: None,
            })
    };
    match bitmap {
        Some(bitmap) => hand_out(ctx, out, Object::Image(Box::new(bitmap))),
        None => OUT_OF_MEMORY,
    }
}

/// A copy in our own memory, with the same format and palette.
fn duplicate(mem: &Memory, from: &Bitmap) -> Option<Bitmap> {
    let mut copy = Bitmap::new(from.width, from.height, from.format)?;
    copy.palette = from.palette.clone();
    copy.dpi = from.dpi;
    for y in 0..from.height {
        // A row the program's memory doesn't have stays zero.
        let (Some(row), Some(range)) = (from.read_row(mem, y), copy.own_row(y)) else {
            continue;
        };
        if let Pixels::Ours(all) = &mut copy.pixels
            && let Some(to) = all.get_mut(range)
        {
            for (to, from) in to.iter_mut().zip(row) {
                *to = from;
            }
        }
    }
    Some(copy)
}

pub fn clone(ctx: &mut Context, image: Uptr, out: Uptr) -> u32 {
    let Some(out) = pointer(out) else {
        return INVALID_PARAMETER;
    };
    let copy = super::with_image(image, |bitmap| duplicate(&ctx.memory, bitmap));
    match copy {
        None => INVALID_PARAMETER,
        Some(None) => OUT_OF_MEMORY,
        Some(Some(copy)) => hand_out(ctx, out, Object::Image(Box::new(copy))),
    }
}

pub fn dispose(ctx: &mut Context, image: Uptr) -> u32 {
    let Some(mut bitmap) = super::take_image(image) else {
        return INVALID_PARAMETER;
    };
    if let Some(lock) = bitmap.lock.take() {
        lock.free(ctx);
    }
    OK
}

pub fn width(ctx: &mut Context, image: Uptr, out: Uptr) -> u32 {
    match super::with_image(image, |b| b.width) {
        Some(v) => write_u32(ctx, out, v),
        None => INVALID_PARAMETER,
    }
}

pub fn height(ctx: &mut Context, image: Uptr, out: Uptr) -> u32 {
    match super::with_image(image, |b| b.height) {
        Some(v) => write_u32(ctx, out, v),
        None => INVALID_PARAMETER,
    }
}

pub fn pixel_format(ctx: &mut Context, image: Uptr, out: Uptr) -> u32 {
    match super::with_image(image, |b| b.format) {
        Some(v) => write_u32(ctx, out, v),
        None => INVALID_PARAMETER,
    }
}

/// The bytes of a ColorPalette of `entries` colours: Flags, Count and the entries.
fn palette_bytes(entries: usize) -> u32 {
    u32::try_from(entries)
        .unwrap_or(u32::MAX)
        .saturating_mul(4)
        .saturating_add(8)
}

pub fn palette_size(ctx: &mut Context, image: Uptr, out: Uptr) -> u32 {
    // Without a palette it is sizeof(ColorPalette), which has room for one entry.
    match super::with_image(image, |b| palette_bytes(b.palette.entries.len()).max(12)) {
        Some(v) => write_u32(ctx, out, v),
        None => INVALID_PARAMETER,
    }
}

pub fn palette(ctx: &mut Context, image: Uptr, out: Uptr, size: i32) -> u32 {
    let Some(palette) = super::with_image(image, |b| b.palette.clone()) else {
        return INVALID_PARAMETER;
    };
    let (Some(out), Ok(size)) = (pointer(out), u32::try_from(size)) else {
        return INVALID_PARAMETER;
    };
    if size < palette_bytes(palette.entries.len()) {
        return INSUFFICIENT_BUFFER;
    }
    let count = u32::try_from(palette.entries.len()).unwrap_or(u32::MAX);
    let bytes: Vec<u8> = [palette.flags, count]
        .iter()
        .chain(&palette.entries)
        .flat_map(|v| v.to_le_bytes())
        .collect();
    if guest::write_user(&mut ctx.memory, out, &bytes) {
        OK
    } else {
        INVALID_PARAMETER
    }
}
