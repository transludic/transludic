// provenance: clean Microsoft's GDI+ pages, Wine's dlls/gdiplus/tests, recorded runs of gdip22.c
//! Graphics objects and GdipDrawImage(Rect)I: the picture is laid over a DC or a bitmap with its
//! alpha. Integer pixel X of the destination shows the source at (X - x) * source width / width;
//! the rows of pixels `draw ...` of gdip22.c are what this follows. A picture's own size is
//! not a whole number of pixels when its dpi isn't the destination's (`own size` of gdip_rev.c).

use runtime::{Context, Memory};

use super::format;
use super::hbitmap::{Blocks, INFO, write_header};
use super::image::{self, Bitmap, MAX_BYTES};
use super::{
    GENERIC_ERROR, INVALID_PARAMETER, NOT_IMPLEMENTED, OK, OUT_OF_MEMORY, Object, WRONG_STATE,
    pointer, read_u32,
};
use crate::Uptr;
use crate::gdi32::{self, HDC};
use crate::guest;

const SRCCOPY: u32 = 0x00cc_0020;
// GetObjectType (wingdi.h).
const OBJ_DC: u32 = 3;
const OBJ_METADC: u32 = 4;
const OBJ_MEMDC: u32 = 10;
const OBJ_ENHMETADC: u32 = 12;

#[derive(Clone, Copy)]
enum Filter {
    Nearest,
    Bilinear,
    Bicubic,
}

#[derive(Clone, Copy)]
enum Target {
    Dc(u32),
    Image(u32),
}

#[derive(Clone, Copy)]
pub struct Graphics {
    target: Target,
    filter: Filter,
}

/// The picture as straight ARGB, a copy, so that drawing holds no lock.
struct Source {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
}

/// Where the picture goes: the sizes the program gives may be negative.
#[derive(Clone, Copy)]
struct Place {
    x: i64,
    y: i64,
    width: f64,
    height: f64,
    /// Destination pixel x + d shows the source at d * across.0 / across.1.
    across: (f64, f64),
    down: (f64, f64),
}

/// The whole pixels that a side starting at `start` covers: both ends go to the nearest pixel.
fn covered(start: i64, size: f64) -> (i64, i64) {
    let start = start as f64;
    let end = start + size;
    let nearest = |v: f64| (v + 0.5).floor() as i64;
    (nearest(start.min(end)), nearest(start.max(end)))
}

/// Catmull and Rom's cubic: the weights of the four pixels around a point `t` after the second.
fn cubic(t: f64) -> [(i64, f64); 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        (-1, -0.5 * t3 + t2 - 0.5 * t),
        (0, 1.5 * t3 - 2.5 * t2 + 1.0),
        (1, -1.5 * t3 + 2.0 * t2 + 0.5 * t),
        (2, 0.5 * t3 - 0.5 * t2),
    ]
}

fn linear(t: f64) -> [(i64, f64); 4] {
    [(0, 1.0 - t), (1, t), (0, 0.0), (0, 0.0)]
}

impl Source {
    /// The pixel; nothing of the picture is outside it.
    fn pixel(&self, x: i64, y: i64) -> u32 {
        let inside = |v: i64, size: u32| u32::try_from(v).ok().filter(|&v| v < size);
        let (Some(x), Some(y)) = (inside(x, self.width), inside(y, self.height)) else {
            return 0;
        };
        let at = (y as usize)
            .saturating_mul(self.width as usize)
            .saturating_add(x as usize);
        self.pixels.get(at).copied().unwrap_or(0)
    }

    /// The colour at (u, v) of the picture; pixel (i, j) is at the point (i, j).
    fn sample(&self, u: f64, v: f64, filter: Filter) -> u32 {
        let taps: fn(f64) -> [(i64, f64); 4] = match filter {
            Filter::Nearest => {
                return self.pixel((u + 0.5).floor() as i64, (v + 0.5).floor() as i64);
            }
            Filter::Bilinear => linear,
            Filter::Bicubic => cubic,
        };
        let (left, top) = (u.floor(), v.floor());
        let (across, down) = (taps(u - left), taps(v - top));
        // Weighted with their alpha, so that a transparent pixel gives no colour.
        let mut sum = [0.0f64; 4];
        for (dy, wy) in down {
            for (dx, wx) in across {
                let weight = wx * wy;
                if weight == 0.0 {
                    continue;
                }
                let pixel = self.pixel(
                    (left as i64).saturating_add(dx),
                    (top as i64).saturating_add(dy),
                );
                let [a, r, g, b] = format::split(pixel).map(f64::from);
                let alpha = weight * a;
                for (sum, value) in sum.iter_mut().zip([alpha, alpha * r, alpha * g, alpha * b]) {
                    *sum += value;
                }
            }
        }
        let [a, r, g, b] = sum;
        if a <= 0.0 {
            return 0;
        }
        let byte = |v: f64| v.round().max(0.0).min(255.0) as u32;
        format::argb(byte(a), byte(r / a), byte(g / a), byte(b / a))
    }

    /// What pixel (x, y) of the destination gets from the picture.
    fn at(&self, place: Place, x: i64, y: i64, filter: Filter) -> u32 {
        let along = |d: i64, start: i64, (step, per): (f64, f64)| {
            d.saturating_sub(start) as f64 * step / per
        };
        self.sample(
            along(x, place.x, place.across),
            along(y, place.y, place.down),
            filter,
        )
    }
}

/// Source over a pixel of a DC, whose colour counts as opaque. The fourth byte, which a 32-bit
/// DIB section keeps, gets the alpha of the two together (`draw on a DC` of gdip_rev.c).
fn over_dc(source: u32, under: u32) -> u32 {
    let [a, r, g, b] = format::split(source);
    let [ua, ur, ug, ub] = format::split(under);
    let mix = |s: u32, d: u32| {
        s.saturating_mul(a)
            .saturating_add(d.saturating_mul(255u32.saturating_sub(a)))
            .saturating_add(127)
            .wrapping_div(255)
    };
    format::argb(mix(255, ua), mix(r, ur), mix(g, ug), mix(b, ub))
}

/// Source over a pixel of a bitmap, both straight ARGB, with the recorded truncation.
fn over(source: u32, under: u32) -> u32 {
    let [a, r, g, b] = format::split(source);
    let [ua, ur, ug, ub] = format::split(under);
    let rest = ua
        .saturating_mul(255u32.saturating_sub(a))
        .wrapping_div(255);
    let alpha = a.saturating_add(rest);
    let mix = |s: u32, d: u32| {
        s.saturating_mul(a)
            .saturating_add(d.saturating_mul(rest))
            .checked_div(alpha)
            .unwrap_or(0)
    };
    format::argb(alpha, mix(r, ur), mix(g, ug), mix(b, ub))
}

fn on_bitmap(mem: &mut Memory, bitmap: &mut Bitmap, source: &Source, place: Place, filter: Filter) {
    let (left, right) = covered(place.x, place.width);
    let (top, bottom) = covered(place.y, place.height);
    let columns = left.max(0)..right.min(i64::from(bitmap.width));
    for y in top.max(0)..bottom.min(i64::from(bitmap.height)) {
        let Ok(row_number) = u32::try_from(y) else {
            continue;
        };
        let Some(mut row) = bitmap.read_row(mem, row_number) else {
            continue;
        };
        for x in columns.clone() {
            let new = source.at(place, x, y, filter);
            if new >> 24 == 0 {
                continue;
            }
            let x = x as usize;
            let stored = format::load(&row, x, bitmap.format);
            let under = format::decode(stored, bitmap.format, &bitmap.palette);
            let value = format::encode(over(new, under), bitmap.format, &bitmap.palette);
            format::store(&mut row, x, bitmap.format, value);
        }
        bitmap.write_row(mem, row_number, &row);
    }
}

/// The part of the destination inside the DC's clipping box: left, top, width, height.
fn visible(
    ctx: &mut Context,
    dc: HDC,
    place: Place,
    blocks: &mut Blocks,
) -> Result<Option<(i64, i64, u32, u32)>, u32> {
    let rect = blocks.add(ctx, 16).ok_or(OUT_OF_MEMORY)?;
    if gdi32::GetClipBox(ctx, dc, crate::Ptr::new(rect)) == 0 {
        return Err(GENERIC_ERROR);
    }
    let field = |at: u32| {
        rect.checked_add(at)
            .and_then(|a| read_u32(ctx, a))
            .map(|v| i64::from(v as i32))
    };
    let (Some(clip_left), Some(clip_top), Some(clip_right), Some(clip_bottom)) =
        (field(0), field(4), field(8), field(12))
    else {
        return Err(GENERIC_ERROR);
    };
    let (left, right) = covered(place.x, place.width);
    let (top, bottom) = covered(place.y, place.height);
    let (left, top) = (left.max(clip_left), top.max(clip_top));
    let width = right.min(clip_right).saturating_sub(left);
    let height = bottom.min(clip_bottom).saturating_sub(top);
    if width <= 0 || height <= 0 {
        return Ok(None);
    }
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return Err(OUT_OF_MEMORY);
    };
    if u64::from(width).saturating_mul(u64::from(height)) > u64::from(MAX_BYTES >> 2) {
        return Err(OUT_OF_MEMORY);
    }
    Ok(Some((left, top, width, height)))
}

/// Draw on a DC through gdi32: its pixels go into a DIB section of ours, and back.
fn on_dc(
    ctx: &mut Context,
    dc: HDC,
    source: &Source,
    place: Place,
    filter: Filter,
    blocks: &mut Blocks,
) -> Result<(), u32> {
    let Some((left, top, width, height)) = visible(ctx, dc, place, blocks)? else {
        return Ok(());
    };
    let info = blocks.add(ctx, INFO).ok_or(OUT_OF_MEMORY)?;
    let bits_at = blocks.add(ctx, 8).ok_or(OUT_OF_MEMORY)?;
    if !write_header(ctx, info, (width, height), 32, 0) {
        return Err(OUT_OF_MEMORY);
    }
    let memory_dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    if memory_dc.is_null() {
        return Err(GENERIC_ERROR);
    }
    let dib = gdi32::CreateDIBSection(
        ctx,
        memory_dc,
        crate::Ptr::new(info),
        0,
        crate::Ptr::new(bits_at),
        0,
        0,
    );
    let bits = read_u32(ctx, bits_at).filter(|&b| b != 0);
    let (Some(bits), false) = (bits, dib.is_null()) else {
        gdi32::DeleteDC(ctx, memory_dc);
        return Err(OUT_OF_MEMORY);
    };
    let old = gdi32::SelectObject(ctx, memory_dc, dib);
    // The sizes are under MAX_BYTES, the corner is inside the clipping box.
    let (w, h) = (width as i32, height as i32);
    let (x, y) = (left as i32, top as i32);
    let read = gdi32::BitBlt(ctx, memory_dc, 0, 0, w, h, dc, x, y, SRCCOPY);
    if read {
        let line = width.saturating_mul(4);
        for row in 0..height {
            let Some(at) = row.checked_mul(line).and_then(|o| bits.checked_add(o)) else {
                break;
            };
            let Some(mut pixels) =
                guest::user_bytes(&ctx.memory, at, line as usize).map(<[u8]>::to_vec)
            else {
                break;
            };
            for column in 0..width {
                let new = source.at(
                    place,
                    left.saturating_add(i64::from(column)),
                    top.saturating_add(i64::from(row)),
                    filter,
                );
                if new >> 24 == 0 {
                    continue;
                }
                let column = column as usize;
                let under = format::load(&pixels, column, format::RGB_32) as u32;
                let mixed = u64::from(over_dc(new, under));
                format::store(&mut pixels, column, format::RGB_32, mixed);
            }
            guest::write_user(&mut ctx.memory, at, &pixels);
        }
        gdi32::BitBlt(ctx, dc, x, y, w, h, memory_dc, 0, 0, SRCCOPY);
    }
    gdi32::SelectObject(ctx, memory_dc, old);
    gdi32::DeleteObject(ctx, dib);
    gdi32::DeleteDC(ctx, memory_dc);
    if read { Ok(()) } else { Err(GENERIC_ERROR) }
}

fn source_of(mem: &Memory, bitmap: &Bitmap) -> Option<Source> {
    let count = u64::from(bitmap.width).checked_mul(u64::from(bitmap.height))?;
    if count > u64::from(MAX_BYTES >> 2) {
        return None;
    }
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(usize::try_from(count).ok()?)
        .ok()?;
    for y in 0..bitmap.height {
        match bitmap.argb_row(mem, y) {
            Some(row) => pixels.extend(row),
            // A row the program's memory doesn't have draws nothing.
            None => pixels.resize(pixels.len().saturating_add(bitmap.width as usize), 0),
        }
    }
    Some(Source {
        width: bitmap.width,
        height: bitmap.height,
        pixels,
    })
}

/// What a draw call needs, taken from the table: without a size, the picture's own at its dpi,
/// which is not rounded.
fn prepare(
    mem: &Memory,
    graphics: Uptr,
    image: Uptr,
    (x, y): (i32, i32),
    size: Option<(i32, i32)>,
) -> Result<(Graphics, Source, Place), u32> {
    let mut state = super::state();
    let Some(&mut Object::Graphics(graphics)) = super::object(&mut state, graphics) else {
        return Err(INVALID_PARAMETER);
    };
    let dpi = match graphics.target {
        Target::Dc(_) => (96.0, 96.0),
        Target::Image(target) => match state.objects.get(&target) {
            Some(Object::Image(bitmap)) => bitmap.dpi,
            _ => return Err(INVALID_PARAMETER),
        },
    };
    let Some(Object::Image(bitmap)) = super::object(&mut state, image) else {
        return Err(INVALID_PARAMETER);
    };
    // Drawing into a locked bitmap works, drawing one doesn't (recorded).
    if bitmap.lock.is_some() {
        return Err(WRONG_STATE);
    }
    // A side of `pixels` drawn over `size` pixels, or over as many inches as it has.
    let side = |pixels: u32, size: Option<i32>, to_dpi: f32, from_dpi: f32| match size {
        Some(size) => (f64::from(size), (f64::from(pixels), f64::from(size))),
        None => {
            let (to, from) = (f64::from(to_dpi), f64::from(from_dpi));
            (f64::from(pixels) * to / from, (from, to))
        }
    };
    let (width, across) = side(bitmap.width, size.map(|s| s.0), dpi.0, bitmap.dpi.0);
    let (height, down) = side(bitmap.height, size.map(|s| s.1), dpi.1, bitmap.dpi.1);
    let place = Place {
        x: i64::from(x),
        y: i64::from(y),
        width,
        height,
        across,
        down,
    };
    let source = source_of(mem, bitmap).ok_or(OUT_OF_MEMORY)?;
    Ok((graphics, source, place))
}

pub fn draw(
    ctx: &mut Context,
    graphics: Uptr,
    image: Uptr,
    at: (i32, i32),
    size: Option<(i32, i32)>,
) -> u32 {
    let (graphics, source, place) = match prepare(&ctx.memory, graphics, image, at, size) {
        Ok(v) => v,
        Err(status) => return status,
    };
    if place.width == 0.0 || place.height == 0.0 {
        return OK;
    }
    match graphics.target {
        Target::Dc(dc) => {
            let mut blocks = Blocks(Vec::new());
            let result = on_dc(
                ctx,
                HDC::from_raw(dc),
                &source,
                place,
                graphics.filter,
                &mut blocks,
            );
            blocks.free(ctx);
            result.err().unwrap_or(OK)
        }
        Target::Image(target) => match super::state().objects.get_mut(&target) {
            Some(Object::Image(bitmap)) => {
                on_bitmap(&mut ctx.memory, bitmap, &source, place, graphics.filter);
                OK
            }
            _ => INVALID_PARAMETER,
        },
    }
}

/// A Graphics of the default interpolation mode, which is bilinear.
fn new_graphics(ctx: &mut Context, out: u32, target: Target) -> u32 {
    let graphics = Graphics {
        target,
        filter: Filter::Bilinear,
    };
    image::hand_out(ctx, out, Object::Graphics(graphics))
}

pub fn from_image(ctx: &mut Context, image: Uptr, out: Uptr) -> u32 {
    let Some(out) = pointer(out) else {
        return INVALID_PARAMETER;
    };
    let Some(format) = super::with_image(image, |bitmap| bitmap.format) else {
        return INVALID_PARAMETER;
    };
    // Microsoft's Graphics(Image*) page lists these among the formats that can't be drawn on.
    if matches!(format, format::GRAY_16 | format::ARGB_1555) {
        return OUT_OF_MEMORY;
    }
    let Ok(handle) = u32::try_from(image.0) else {
        return INVALID_PARAMETER;
    };
    new_graphics(ctx, out, Target::Image(handle))
}

pub fn from_hdc(ctx: &mut Context, hdc: Uptr, out: Uptr) -> u32 {
    let Some(out) = pointer(out) else {
        return INVALID_PARAMETER;
    };
    let Some(hdc) = pointer(hdc) else {
        return OUT_OF_MEMORY;
    };
    match gdi32::GetObjectType(ctx, HDC::from_raw(hdc)) {
        OBJ_DC | OBJ_MEMDC => new_graphics(ctx, out, Target::Dc(hdc)),
        OBJ_METADC | OBJ_ENHMETADC => {
            crate::faked::faked!(
                kind: "refused",
                "gdiplus",
                "GdipCreateFromHDC: a metafile DC"
            );
            NOT_IMPLEMENTED
        }
        _ => OUT_OF_MEMORY,
    }
}

pub fn delete(graphics: Uptr) -> u32 {
    let mut state = super::state();
    let Some(handle) = u32::try_from(graphics.0).ok() else {
        return INVALID_PARAMETER;
    };
    if !matches!(state.objects.get(&handle), Some(Object::Graphics(_))) {
        return INVALID_PARAMETER;
    }
    state.objects.remove(&handle);
    OK
}

pub fn set_interpolation(graphics: Uptr, mode: i32) -> u32 {
    let mut state = super::state();
    let Some(Object::Graphics(graphics)) = super::object(&mut state, graphics) else {
        return INVALID_PARAMETER;
    };
    // InterpolationMode: Default, LowQuality, HighQuality, Bilinear, Bicubic, NearestNeighbor,
    // HighQualityBilinear, HighQualityBicubic.
    graphics.filter = match mode {
        0 | 1 | 3 | 6 => Filter::Bilinear,
        2 | 4 | 7 => Filter::Bicubic,
        5 => Filter::Nearest,
        _ => return INVALID_PARAMETER,
    };
    OK
}
