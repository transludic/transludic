// provenance: clean the PNG specification, Microsoft's BITMAPFILEHEADER and BITMAPINFOHEADER pages, recorded runs of gdip22.c
//! The picture files that GdipCreateBitmapFromStream reads: PNG, BMP and JPEG. GIF and ICO are
//! recognised and refused (faked!). The statuses for no picture, a cut one and an empty stream
//! are recorded rows of gdip22.c.

use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use super::format;
use super::image::{Bitmap, MAX_BYTES, zeros};
use super::{GENERIC_ERROR, INVALID_PARAMETER, NOT_IMPLEMENTED, OUT_OF_MEMORY};

const INCHES_A_METRE: f32 = 0.0254;

pub fn decode(bytes: &[u8]) -> Result<Bitmap, u32> {
    if bytes.is_empty() {
        Err(INVALID_PARAMETER)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(bytes)
    } else if bytes.starts_with(b"BM") {
        bmp(bytes)
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        jpeg(bytes)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        crate::faked::faked!(
            kind: "refused",
            "gdiplus",
            "GdipCreateBitmapFromStream: a GIF picture"
        );
        Err(NOT_IMPLEMENTED)
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        crate::faked::faked!(
            kind: "refused",
            "gdiplus",
            "GdipCreateBitmapFromStream: an icon"
        );
        Err(NOT_IMPLEMENTED)
    } else {
        // Windows also reads TIFF, WMF and EMF; anything else is no picture.
        Err(GENERIC_ERROR)
    }
}

/// An empty bitmap for a picture of this size.
fn blank(width: u32, height: u32, format: u32) -> Result<Bitmap, u32> {
    if width == 0 || height == 0 {
        return Err(GENERIC_ERROR);
    }
    Bitmap::new(width, height, format).ok_or(OUT_OF_MEMORY)
}

fn png(bytes: &[u8]) -> Result<Bitmap, u32> {
    // IHDR is the first chunk: its colour type is byte 25 of the file.
    let indexed = bytes.get(25) == Some(&3);
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    if !indexed {
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    } else {
        decoder.set_transformations(png::Transformations::IDENTITY);
    }
    let mut reader = decoder.read_info().map_err(|_| GENERIC_ERROR)?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    // Refuse a size before the decoder's buffer is made.
    if u64::from(width).saturating_mul(u64::from(height)) > u64::from(MAX_BYTES >> 2) {
        return Err(OUT_OF_MEMORY);
    }
    let dpi = match info.pixel_dims {
        Some(png::PixelDimensions {
            xppu,
            yppu,
            unit: png::Unit::Meter,
        }) if xppu != 0 && yppu != 0 => {
            Some((xppu as f32 * INCHES_A_METRE, yppu as f32 * INCHES_A_METRE))
        }
        _ => None,
    };
    let colours = info.palette.as_deref().map(<[u8]>::to_vec);
    let alphas = info.trns.as_deref().map(<[u8]>::to_vec);
    let mut data = zeros(reader.output_buffer_size()).ok_or(OUT_OF_MEMORY)?;
    let frame = reader.next_frame(&mut data).map_err(|_| GENERIC_ERROR)?;

    let mut bitmap = if indexed {
        let format = match frame.bit_depth {
            png::BitDepth::One => format::INDEXED_1,
            png::BitDepth::Four => format::INDEXED_4,
            _ => format::INDEXED_8,
        };
        let mut bitmap = blank(width, height, format)?;
        let alphas = alphas.unwrap_or_default();
        bitmap.palette.entries = colours
            .unwrap_or_default()
            .chunks(3)
            .enumerate()
            .map(|(i, c)| {
                let part = |at: usize| u32::from(c.get(at).copied().unwrap_or(0));
                let alpha = u32::from(alphas.get(i).copied().unwrap_or(255));
                format::argb(alpha, part(0), part(1), part(2))
            })
            .collect();
        let has_alpha = bitmap.palette.entries.iter().any(|&c| c >> 24 != 0xff);
        bitmap.palette.flags = if has_alpha {
            format::PALETTE_HAS_ALPHA
        } else {
            0
        };
        bitmap
    } else {
        let format = match frame.color_type {
            png::ColorType::Rgb => format::RGB_24,
            _ => format::ARGB,
        };
        blank(width, height, format)?
    };

    for y in 0..height {
        let start = (y as usize).saturating_mul(frame.line_size);
        let row = data
            .get(start..start.saturating_add(frame.line_size))
            .ok_or(GENERIC_ERROR)?;
        if indexed && frame.bit_depth == png::BitDepth::Two {
            let wide: Vec<u8> = (0..width as usize)
                .map(|x| {
                    let byte = row.get(x >> 2).copied().unwrap_or(0);
                    byte.wrapping_shr((!x & 3) as u32 * 2) & 3
                })
                .collect();
            bitmap.set_own_row(y, &wide);
        } else if indexed {
            bitmap.set_own_row(y, row);
        } else {
            bitmap.set_own_row(y, &bgr(row, width, frame.color_type));
        }
    }
    if let Some(dpi) = dpi {
        bitmap.dpi = dpi;
    }
    Ok(bitmap)
}

/// A decoded 8-bit row as a bitmap has it: blue first; three bytes a pixel for RGB, else four.
fn bgr(row: &[u8], width: u32, colour: png::ColorType) -> Vec<u8> {
    let channels = match colour {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgba => 4,
        _ => 3,
    };
    let mut out = Vec::new();
    for x in 0..width as usize {
        let at = x.saturating_mul(channels);
        let part = |i: usize| row.get(at.saturating_add(i)).copied().unwrap_or(0);
        match colour {
            png::ColorType::Grayscale => out.extend([part(0), part(0), part(0), 0xff]),
            png::ColorType::GrayscaleAlpha => out.extend([part(0), part(0), part(0), part(1)]),
            png::ColorType::Rgba => out.extend([part(2), part(1), part(0), part(3)]),
            _ => out.extend([part(2), part(1), part(0)]),
        }
    }
    out
}

fn jpeg(bytes: &[u8]) -> Result<Bitmap, u32> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(bytes, options);
    decoder.decode_headers().map_err(|_| GENERIC_ERROR)?;
    let info = decoder.info().ok_or(GENERIC_ERROR)?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    let mut bitmap = blank(width, height, format::RGB_24)?;
    let data = decoder.decode().map_err(|_| GENERIC_ERROR)?;
    let pixels = (width as usize).saturating_mul(height as usize);
    // The decoder leaves a grey picture grey.
    let channels = if data.len() == pixels { 1 } else { 3 };
    let line = (width as usize).saturating_mul(channels);
    for y in 0..height {
        let start = (y as usize).saturating_mul(line);
        let row = data
            .get(start..start.saturating_add(line))
            .ok_or(GENERIC_ERROR)?;
        let out: Vec<u8> = if channels == 1 {
            row.iter().flat_map(|&g| [g, g, g]).collect()
        } else {
            bgr(row, width, png::ColorType::Rgb)
        };
        bitmap.set_own_row(y, &out);
    }
    if let Some(dpi) = jfif_dpi(bytes) {
        bitmap.dpi = dpi;
    }
    Ok(bitmap)
}

/// The density in the JFIF header, which follows the picture's first marker (the decoder doesn't
/// give it): "JFIF" and a 0, two version bytes, the unit (1 an inch, 2 a centimetre), then the
/// horizontal and vertical density, high byte first.
fn jfif_dpi(bytes: &[u8]) -> Option<(f32, f32)> {
    let header = bytes.get(2..18)?.first_chunk::<16>()?;
    let [
        0xff,
        0xe0,
        _,
        _,
        b'J',
        b'F',
        b'I',
        b'F',
        0,
        _,
        _,
        unit,
        x1,
        x0,
        y1,
        y0,
    ] = *header
    else {
        return None;
    };
    let scale = match unit {
        1 => 1.0,
        2 => 2.54,
        _ => return None,
    };
    let (x, y) = (u16::from_be_bytes([x1, x0]), u16::from_be_bytes([y1, y0]));
    (x != 0 && y != 0).then(|| (f32::from(x) * scale, f32::from(y) * scale))
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u32, u32> {
    let b = bytes.get(at..).and_then(<[u8]>::first_chunk);
    b.map(|b| u32::from(u16::from_le_bytes(*b)))
        .ok_or(GENERIC_ERROR)
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, u32> {
    let b = bytes.get(at..).and_then(<[u8]>::first_chunk);
    b.map(|b| u32::from_le_bytes(*b)).ok_or(GENERIC_ERROR)
}

fn refuse_bmp() -> u32 {
    crate::faked::faked!(
        kind: "refused",
        "gdiplus",
        "GdipCreateBitmapFromStream: a compressed BMP or unusual colour masks"
    );
    NOT_IMPLEMENTED
}

struct BmpHeader {
    width: u32,
    height: u32,
    bottom_up: bool,
    bits: u32,
    compression: u32,
    /// Where the colour table starts, and how long one of its entries is.
    table: usize,
    entry: usize,
    colours: u32,
    pixels_per_metre: (u32, u32),
}

/// BITMAPCOREHEADER, or BITMAPINFOHEADER and its longer successors, after the file's 14 bytes.
fn bmp_header(bytes: &[u8]) -> Result<BmpHeader, u32> {
    let size = u32_at(bytes, 14)?;
    let table = 14usize.saturating_add(size as usize);
    if size == 12 {
        return Ok(BmpHeader {
            width: u16_at(bytes, 18)?,
            height: u16_at(bytes, 20)?,
            bottom_up: true,
            bits: u16_at(bytes, 24)?,
            compression: 0,
            table,
            entry: 3,
            colours: 0,
            pixels_per_metre: (0, 0),
        });
    }
    if size < 40 {
        return Err(GENERIC_ERROR);
    }
    let width = u32_at(bytes, 18)? as i32;
    let height = u32_at(bytes, 22)? as i32;
    Ok(BmpHeader {
        width: u32::try_from(width).map_err(|_| GENERIC_ERROR)?,
        height: height.unsigned_abs(),
        bottom_up: height > 0,
        bits: u16_at(bytes, 28)?,
        compression: u32_at(bytes, 30)?,
        table,
        entry: 4,
        colours: u32_at(bytes, 46)?,
        pixels_per_metre: (u32_at(bytes, 38)?, u32_at(bytes, 42)?),
    })
}

fn bmp(bytes: &[u8]) -> Result<Bitmap, u32> {
    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;
    let offset = u32_at(bytes, 10)? as usize;
    let header = bmp_header(bytes)?;
    if !matches!(header.compression, BI_RGB | BI_BITFIELDS) {
        return Err(refuse_bmp());
    }
    // The three masks follow a 40-byte header, at the place where the longer ones have them.
    let masks = if header.compression == BI_BITFIELDS {
        Some((u32_at(bytes, 54)?, u32_at(bytes, 58)?, u32_at(bytes, 62)?))
    } else {
        None
    };
    let format = match (header.bits, masks) {
        (1, None) => format::INDEXED_1,
        (4, None) => format::INDEXED_4,
        (8, None) => format::INDEXED_8,
        (16, None | Some((0x7c00, 0x03e0, 0x001f))) => format::RGB_555,
        (16, Some((0xf800, 0x07e0, 0x001f))) => format::RGB_565,
        (24, None) => format::RGB_24,
        (32, None | Some((0x00ff_0000, 0x0000_ff00, 0x0000_00ff))) => format::RGB_32,
        (_, Some(_)) => return Err(refuse_bmp()),
        _ => return Err(GENERIC_ERROR),
    };
    let mut bitmap = blank(header.width, header.height, format)?;
    if format::indexed(format) {
        let most = 1u32.wrapping_shl(header.bits);
        let count = match header.colours {
            0 => most,
            n => n.min(most),
        };
        let mut entries = Vec::new();
        for i in 0..count as usize {
            let at = header.table.saturating_add(i.saturating_mul(header.entry));
            let Some(&[b, g, r]) = bytes.get(at..).and_then(<[u8]>::first_chunk) else {
                return Err(GENERIC_ERROR);
            };
            entries.push(format::argb(0xff, r.into(), g.into(), b.into()));
        }
        bitmap.palette = format::Palette { flags: 0, entries };
    }
    // The file's rows are a bitmap's rows, up to their order.
    let stride = format::stride(header.width, format).ok_or(GENERIC_ERROR)? as usize;
    let len = format::row_bytes(header.width, format).ok_or(GENERIC_ERROR)? as usize;
    for y in 0..header.height {
        let from = if header.bottom_up {
            header.height.saturating_sub(1).saturating_sub(y)
        } else {
            y
        };
        let start = offset.saturating_add((from as usize).saturating_mul(stride));
        let row = bytes
            .get(start..start.saturating_add(len))
            .ok_or(GENERIC_ERROR)?;
        bitmap.set_own_row(y, row);
    }
    let (x, y) = header.pixels_per_metre;
    if x != 0 && y != 0 {
        bitmap.dpi = (x as f32 * INCHES_A_METRE, y as f32 * INCHES_A_METRE);
    }
    Ok(bitmap)
}
