// provenance: clean Microsoft's GDI bitmap pages, Wine's dlls/gdiplus/tests/image.c, recorded runs of gdip22.c
//! GdipCreateBitmapFromHBITMAP: a copy of a GDI bitmap's pixels, read with GetDIBits in the
//! bitmap's own depth. An HPALETTE is not used.

use runtime::Context;

use super::format::{self, Palette};
use super::image::{self, Bitmap, MAX_BYTES};
use super::{GENERIC_ERROR, INVALID_PARAMETER, OUT_OF_MEMORY, Object, pointer, read_u32};
use crate::Uptr;
use crate::gdi32::{self, HBITMAP, HDC};
use crate::guest;

// BITMAPINFOHEADER (wingdi.h), then room for 256 colours.
const HEADER: u32 = 40;
pub const INFO: u32 = HEADER + 256 * 4;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

/// A top-down BITMAPINFOHEADER at `info`, all other bytes of the block zero. With no size it is
/// what GetDIBits takes to ask for the bitmap's own.
pub fn write_header(
    ctx: &mut Context,
    info: u32,
    (width, height): (u32, u32),
    bits: u32,
    compression: u32,
) -> bool {
    let top_down = 0u32.wrapping_sub(height);
    let planes_and_bits = 1 | (bits << 16);
    let words = [HEADER, width, top_down, planes_and_bits, compression];
    let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
    guest::fill(&mut ctx.memory, info, INFO as usize, 0)
        && guest::write_user(&mut ctx.memory, info, &bytes)
}

/// The blocks of the program's heap that the calls into gdi32 need.
pub struct Blocks(pub Vec<u32>);

impl Blocks {
    pub fn add(&mut self, ctx: &mut Context, bytes: u32) -> Option<u32> {
        let heap = crate::kernel32::GetProcessHeap(ctx);
        let flags = crate::kernel32::HEAP_FLAGS::empty();
        let block = crate::kernel32::HeapAlloc(ctx, heap, flags, bytes);
        if block == 0 {
            return None;
        }
        self.0.push(block);
        guest::fill(&mut ctx.memory, block, bytes as usize, 0).then_some(block)
    }

    pub fn free(self, ctx: &mut Context) {
        for block in self.0 {
            let heap = crate::kernel32::GetProcessHeap(ctx);
            crate::kernel32::HeapFree(ctx, heap, 0u32, crate::Ptr::new(block));
        }
    }
}

/// All rows of one bitmap, top first, into `bits`.
#[derive(Clone, Copy)]
struct Request {
    dc: HDC,
    hbm: HBITMAP,
    info: u32,
    bits: u32,
    width: u32,
    height: u32,
}

impl Request {
    fn get(self, ctx: &mut Context, depth: u32, compression: u32) -> Result<(), u32> {
        let size = (self.width, self.height);
        if !write_header(ctx, self.info, size, depth, compression) {
            return Err(OUT_OF_MEMORY);
        }
        let Request {
            dc,
            hbm,
            info,
            bits,
            height,
            ..
        } = self;
        if gdi32::GetDIBits(ctx, dc, hbm, 0, height, bits, info, 0) <= 0 {
            return Err(GENERIC_ERROR);
        }
        Ok(())
    }
}

fn read(ctx: &mut Context, dc: HDC, hbm: HBITMAP, blocks: &mut Blocks) -> Result<Bitmap, u32> {
    let info = blocks.add(ctx, INFO).ok_or(OUT_OF_MEMORY)?;
    // With no bits and a depth of 0, GetDIBits only describes the bitmap.
    let size = HEADER.to_le_bytes();
    if !guest::write_user(&mut ctx.memory, info, &size)
        || gdi32::GetDIBits(ctx, dc, hbm, 0, 0, 0, info, 0) == 0
    {
        return Err(INVALID_PARAMETER);
    }
    let field = |ctx: &Context, at: u32| info.checked_add(at).and_then(|a| read_u32(ctx, a));
    let (Some(width), Some(height), Some(planes_and_bits)) =
        (field(ctx, 4), field(ctx, 8), field(ctx, 12))
    else {
        return Err(GENERIC_ERROR);
    };
    let height = (height as i32).unsigned_abs();
    let depth = planes_and_bits >> 16;
    let format = match depth {
        1 => format::INDEXED_1,
        4 => format::INDEXED_4,
        8 => format::INDEXED_8,
        // Which of the two 16-bit formats it is, the masks below say.
        16 => format::RGB_555,
        24 => format::RGB_24,
        32 => format::RGB_32,
        _ => return Err(INVALID_PARAMETER),
    };
    let stride = format::stride(width, format).ok_or(OUT_OF_MEMORY)?;
    let bytes = stride
        .checked_mul(height)
        .filter(|&b| b != 0 && b <= MAX_BYTES)
        .ok_or(OUT_OF_MEMORY)?;
    let bits = blocks.add(ctx, bytes).ok_or(OUT_OF_MEMORY)?;
    let request = Request {
        dc,
        hbm,
        info,
        bits,
        width,
        height,
    };
    let mut format = format;
    if depth == 16 {
        request.get(ctx, 16, BI_BITFIELDS)?;
        // The green mask is the second of the three after the header.
        if field(ctx, 44) == Some(0x07e0) {
            format = format::RGB_565;
        } else {
            request.get(ctx, 16, BI_RGB)?;
        }
    } else {
        request.get(ctx, depth, BI_RGB)?;
    }
    let mut bitmap = Bitmap::new(width, height, format).ok_or(OUT_OF_MEMORY)?;
    if format::indexed(format) {
        let entries: Vec<u32> = (0..1u32.wrapping_shl(depth))
            .map(|i| {
                let at = HEADER.saturating_add(i.saturating_mul(4));
                field(ctx, at).unwrap_or(0) | 0xff00_0000
            })
            .collect();
        bitmap.palette = Palette { flags: 0, entries };
    }
    for y in 0..height {
        let at = y.checked_mul(stride).and_then(|o| bits.checked_add(o));
        let row = at.and_then(|at| guest::user_bytes(&ctx.memory, at, stride as usize));
        bitmap.set_own_row(y, row.ok_or(GENERIC_ERROR)?);
    }
    Ok(bitmap)
}

pub fn from_hbitmap(ctx: &mut Context, hbm: Uptr, out: Uptr) -> u32 {
    let (Some(hbm), Some(out)) = (pointer(hbm), pointer(out)) else {
        return INVALID_PARAMETER;
    };
    let hbm = HBITMAP::from_raw(hbm);
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    if dc.is_null() {
        return GENERIC_ERROR;
    }
    let mut blocks = Blocks(Vec::new());
    let result = read(ctx, dc, hbm, &mut blocks);
    blocks.free(ctx);
    gdi32::DeleteDC(ctx, dc);
    match result {
        Ok(bitmap) => image::hand_out(ctx, out, Object::Image(Box::new(bitmap))),
        Err(status) => status,
    }
}
