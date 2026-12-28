// provenance: clean Microsoft's GDI+ pages, recorded runs of gdip22.c
//! The pixel formats and the one conversion between them: a pixel is read as it is stored, made
//! straight (not premultiplied) 32-bit ARGB, and stored again. The rounding and the default
//! palettes are those of the recorded 7 x 7 table and `palette` rows of gdip22.c.

pub const INDEXED_1: u32 = 0x0003_0101;
pub const INDEXED_4: u32 = 0x0003_0402;
pub const INDEXED_8: u32 = 0x0003_0803;
pub const GRAY_16: u32 = 0x0010_1004;
pub const RGB_555: u32 = 0x0002_1005;
pub const RGB_565: u32 = 0x0002_1006;
pub const ARGB_1555: u32 = 0x0006_1007;
pub const RGB_24: u32 = 0x0002_1808;
pub const RGB_32: u32 = 0x0002_2009;
pub const ARGB: u32 = 0x0026_200a;
pub const PARGB: u32 = 0x000e_200b;
pub const RGB_48: u32 = 0x0010_300c;
pub const ARGB_64: u32 = 0x0034_400d;
pub const PARGB_64: u32 = 0x001c_400e;

/// ColorPalette.Flags (gdipluscolor.h, PaletteFlags).
pub const PALETTE_HAS_ALPHA: u32 = 1;
const PALETTE_GRAY_SCALE: u32 = 2;
const PALETTE_HALFTONE: u32 = 4;

#[derive(Clone, Default)]
pub struct Palette {
    pub flags: u32,
    pub entries: Vec<u32>,
}

pub fn bits(format: u32) -> u32 {
    (format >> 8) & 0xff
}

pub fn supported(format: u32) -> bool {
    matches!(
        format,
        INDEXED_1
            | INDEXED_4
            | INDEXED_8
            | GRAY_16
            | RGB_555
            | RGB_565
            | ARGB_1555
            | RGB_24
            | RGB_32
            | ARGB
            | PARGB
            | RGB_48
    )
}

pub fn indexed(format: u32) -> bool {
    matches!(format, INDEXED_1 | INDEXED_4 | INDEXED_8)
}

/// The bytes that `width` pixels take.
pub fn row_bytes(width: u32, format: u32) -> Option<u32> {
    let all = u64::from(width).checked_mul(u64::from(bits(format)))?;
    u32::try_from(all.checked_add(7)? >> 3).ok()
}

/// The stride of a bitmap of ours: a row's bytes, up to a multiple of 4.
pub fn stride(width: u32, format: u32) -> Option<u32> {
    Some(row_bytes(width, format)?.checked_add(3)? & !3)
}

const SIXTEEN: [u32; 16] = [
    0xff00_0000,
    0xff80_0000,
    0xff00_8000,
    0xff80_8000,
    0xff00_0080,
    0xff80_0080,
    0xff00_8080,
    0xff80_8080,
    0xffc0_c0c0,
    0xffff_0000,
    0xff00_ff00,
    0xffff_ff00,
    0xff00_00ff,
    0xffff_00ff,
    0xff00_ffff,
    0xffff_ffff,
];

pub fn default_palette(format: u32) -> Palette {
    let (flags, entries) = match format {
        INDEXED_1 => (PALETTE_GRAY_SCALE, vec![0xff00_0000, 0xffff_ffff]),
        INDEXED_4 => (0, SIXTEEN.to_vec()),
        INDEXED_8 => {
            // The 16 colours, 24 entries of nothing, then a cube of 6 x 6 x 6.
            let mut entries = SIXTEEN.to_vec();
            entries.resize(40, 0);
            for red in 0..6u32 {
                for green in 0..6u32 {
                    for blue in 0..6u32 {
                        entries.push(argb(
                            0xff,
                            red.saturating_mul(0x33),
                            green.saturating_mul(0x33),
                            blue.saturating_mul(0x33),
                        ));
                    }
                }
            }
            (PALETTE_HALFTONE, entries)
        }
        _ => (0, Vec::new()),
    };
    Palette { flags, entries }
}

pub fn argb(a: u32, r: u32, g: u32, b: u32) -> u32 {
    ((a & 0xff) << 24) | ((r & 0xff) << 16) | ((g & 0xff) << 8) | (b & 0xff)
}

/// Alpha, red, green, blue.
pub fn split(c: u32) -> [u32; 4] {
    [c >> 24, (c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff]
}

/// The pixel at `x` of a row as it is stored: an index, or its bytes as a little-endian number.
/// Indexed pixels fill a byte from its high end.
pub fn load(row: &[u8], x: usize, format: u32) -> u64 {
    let byte = |at: usize| u64::from(row.get(at).copied().unwrap_or(0));
    match bits(format) {
        1 => byte(x >> 3).wrapping_shr((!x & 7) as u32) & 1,
        4 if x & 1 == 0 => byte(x >> 1) >> 4,
        4 => byte(x >> 1) & 15,
        n => {
            let size = (n >> 3) as usize;
            let start = x.saturating_mul(size);
            (0..size)
                .rev()
                .fold(0, |v, i| (v << 8) | byte(start.saturating_add(i)))
        }
    }
}

/// Store a pixel at `x` of a row, in the form `load` gives.
pub fn store(row: &mut [u8], x: usize, format: u32, value: u64) {
    let mut put = |at: usize, mask: u8, v: u64| {
        if let Some(byte) = row.get_mut(at) {
            *byte = (*byte & !mask) | (v as u8 & mask);
        }
    };
    match bits(format) {
        1 => {
            let shift = (!x & 7) as u32;
            put(
                x >> 3,
                1u8.wrapping_shl(shift),
                (value & 1).wrapping_shl(shift),
            );
        }
        4 if x & 1 == 0 => put(x >> 1, 0xf0, value << 4),
        4 => put(x >> 1, 0x0f, value),
        n => {
            let size = (n >> 3) as usize;
            let start = x.saturating_mul(size);
            for (i, v) in value.to_le_bytes().iter().take(size).enumerate() {
                put(start.saturating_add(i), 0xff, u64::from(*v));
            }
        }
    }
}

fn five(v: u32) -> u32 {
    (v << 3) | (v >> 2)
}

fn six(v: u32) -> u32 {
    (v << 2) | (v >> 4)
}

fn unpremultiply(c: u32, a: u32) -> u32 {
    c.saturating_mul(255).checked_div(a).unwrap_or(0).min(255)
}

fn premultiply(c: u32, a: u32) -> u32 {
    c.saturating_mul(a).saturating_add(127).wrapping_div(255)
}

/// A stored pixel as straight ARGB.
pub fn decode(value: u64, format: u32, palette: &Palette) -> u32 {
    let v = value as u32;
    match format {
        // An index beyond the colour table is transparent black (`file b8out` of gdip_rev.c).
        INDEXED_1 | INDEXED_4 | INDEXED_8 => palette.entries.get(v as usize).copied().unwrap_or(0),
        GRAY_16 => {
            let y = (v >> 8) & 0xff;
            argb(0xff, y, y, y)
        }
        // Windows widens the green of 15-bit pixels with its low three bits (recorded rows
        // `bits of 21005`), red and blue with their high ones.
        RGB_555 | ARGB_1555 => {
            let green = (v >> 5) & 31;
            let alpha = if format == RGB_555 || v & 0x8000 != 0 {
                0xff
            } else {
                0
            };
            argb(
                alpha,
                five((v >> 10) & 31),
                (green << 3) | ((green >> 1) & 7),
                five(v & 31),
            )
        }
        RGB_565 => argb(0xff, five((v >> 11) & 31), six((v >> 5) & 63), five(v & 31)),
        RGB_24 | RGB_32 => v | 0xff00_0000,
        PARGB => {
            let [a, r, g, b] = split(v);
            argb(
                a,
                unpremultiply(r, a),
                unpremultiply(g, a),
                unpremultiply(b, a),
            )
        }
        RGB_48 => argb(
            0xff,
            (value >> 40) as u32,
            (value >> 24) as u32,
            (value >> 8) as u32,
        ),
        _ => v,
    }
}

fn nearest_entry(c: u32, palette: &Palette) -> u64 {
    let distance = |entry: u32| {
        split(c)
            .into_iter()
            .zip(split(entry))
            .fold(0u32, |sum, (a, b)| {
                let d = a.abs_diff(b);
                sum.saturating_add(d.saturating_mul(d))
            })
    };
    palette
        .entries
        .iter()
        .enumerate()
        .min_by_key(|&(_, &entry)| distance(entry))
        .map_or(0, |(i, _)| i as u64)
}

/// Straight ARGB as a stored pixel.
pub fn encode(c: u32, format: u32, palette: &Palette) -> u64 {
    let [a, r, g, b] = split(c);
    let v = match format {
        INDEXED_1 | INDEXED_4 | INDEXED_8 => return nearest_entry(c, palette),
        GRAY_16 => {
            let y = r
                .saturating_mul(77)
                .saturating_add(g.saturating_mul(150))
                .saturating_add(b.saturating_mul(29))
                >> 8;
            y.saturating_mul(257)
        }
        RGB_555 => ((r >> 3) << 10) | ((g >> 3) << 5) | (b >> 3),
        RGB_565 => ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3),
        ARGB_1555 => ((a >> 7) << 15) | ((r >> 3) << 10) | ((g >> 3) << 5) | (b >> 3),
        RGB_24 | RGB_32 => c & 0x00ff_ffff,
        PARGB => argb(a, premultiply(r, a), premultiply(g, a), premultiply(b, a)),
        RGB_48 => {
            let wide = |v: u32| u64::from(v.saturating_mul(257));
            return (wide(r) << 32) | (wide(g) << 16) | wide(b);
        }
        _ => c,
    };
    u64::from(v)
}

/// A row of pixels and what reading it takes.
pub struct Row<'a> {
    pub bytes: &'a [u8],
    pub format: u32,
    pub palette: &'a Palette,
}

impl Row<'_> {
    pub fn argb(&self, x: usize) -> u32 {
        decode(load(self.bytes, x, self.format), self.format, self.palette)
    }
}

/// Convert `count` pixels from `from` at `sx` into `to` at `dx`.
pub fn convert(
    from: &Row<'_>,
    sx: usize,
    to: &mut [u8],
    format: u32,
    palette: &Palette,
    dx: usize,
    count: usize,
) {
    for i in 0..count {
        let x = sx.saturating_add(i);
        let stored = load(from.bytes, x, from.format);
        // The same format keeps the pixel, and 32-bit RGB keeps all four bytes of a 32-bit one
        // (recorded rows `bits of 26200a, read as 22009`).
        let value = if from.format == format || (format == RGB_32 && bits(from.format) == 32) {
            stored
        } else {
            encode(decode(stored, from.format, from.palette), format, palette)
        };
        store(to, dx.saturating_add(i), format, value);
    }
}
