//! Direct3D 9 surface formats and how each is stored in GLES 3 / WebGL2: the GL format, and
//! the conversion of the game's texels (guest memory, Direct3D's layout) into it at upload.
//!
//! WebGL2 has no BGRA uploads, no texture swizzles and no guaranteed S3TC, so:
//! - 8-bit-per-channel BGRA formats are swapped to RGBA on upload;
//! - formats without alpha (X8R8G8B8, R5G6B5, X1R5G5B5) are stored as RGB8, so that alpha reads
//!   as 1 when they are sampled and as destination alpha when they are rendered to;
//! - DXT1-5 are uploaded as they are where the context has S3TC (WEBGL_compressed_texture_s3tc,
//!   GL_EXT_texture_compression_s3tc: `gl_format_s3tc`), else decoded to RGBA8 on the CPU (4 bytes
//!   per texel instead of 0.5-1);
//! - P8 goes through the device's current palette; luminance and alpha formats expand to RGBA8;
//! - one- and two-channel float formats are stored as such, and the shaders fill in the missing
//!   channels as Direct3D does ((r, 1, 1, 1), see `Fixup`).

/// D3DFORMAT values (d3d9types.h).
pub mod fmt {
    pub const R8G8B8: u32 = 20;
    pub const A8R8G8B8: u32 = 21;
    pub const X8R8G8B8: u32 = 22;
    pub const R5G6B5: u32 = 23;
    pub const X1R5G5B5: u32 = 24;
    pub const A1R5G5B5: u32 = 25;
    pub const A4R4G4B4: u32 = 26;
    pub const R3G3B2: u32 = 27;
    pub const A8: u32 = 28;
    pub const A8R3G3B2: u32 = 29;
    pub const X4R4G4B4: u32 = 30;
    pub const A2B10G10R10: u32 = 31;
    pub const A8B8G8R8: u32 = 32;
    pub const X8B8G8R8: u32 = 33;
    pub const G16R16: u32 = 34;
    pub const A2R10G10B10: u32 = 35;
    pub const A16B16G16R16: u32 = 36;
    pub const A8P8: u32 = 40;
    pub const P8: u32 = 41;
    pub const L8: u32 = 50;
    pub const A8L8: u32 = 51;
    pub const A4L4: u32 = 52;
    pub const V8U8: u32 = 60;
    pub const L6V5U5: u32 = 61;
    pub const X8L8V8U8: u32 = 62;
    pub const Q8W8V8U8: u32 = 63;
    pub const V16U16: u32 = 64;
    pub const D16_LOCKABLE: u32 = 70;
    pub const D32: u32 = 71;
    pub const D15S1: u32 = 73;
    pub const D24S8: u32 = 75;
    pub const D24X8: u32 = 77;
    pub const D24X4S4: u32 = 79;
    pub const D16: u32 = 80;
    pub const D32F_LOCKABLE: u32 = 82;
    pub const D24FS8: u32 = 83;
    pub const L16: u32 = 81;
    pub const INDEX16: u32 = 101;
    pub const INDEX32: u32 = 102;
    pub const R16F: u32 = 111;
    pub const G16R16F: u32 = 112;
    pub const A16B16G16R16F: u32 = 113;
    pub const R32F: u32 = 114;
    pub const G32R32F: u32 = 115;
    pub const A32B32G32R32F: u32 = 116;
    const fn fourcc(s: &[u8; 4]) -> u32 {
        u32::from_le_bytes(*s)
    }
    pub const DXT1: u32 = fourcc(b"DXT1");
    pub const DXT2: u32 = fourcc(b"DXT2");
    pub const DXT3: u32 = fourcc(b"DXT3");
    pub const DXT4: u32 = fourcc(b"DXT4");
    pub const DXT5: u32 = fourcc(b"DXT5");
    /// Vendor formats games probe for (hardware shadow maps, depth textures).
    pub const INTZ: u32 = fourcc(b"INTZ");
    pub const NULL: u32 = fourcc(b"NULL");
}

// GL enums (GLES 3.0).
pub const GL_UNSIGNED_BYTE: u32 = 0x1401;
pub const GL_BYTE: u32 = 0x1400;
pub const GL_UNSIGNED_SHORT: u32 = 0x1403;
pub const GL_UNSIGNED_INT: u32 = 0x1405;
pub const GL_FLOAT: u32 = 0x1406;
pub const GL_HALF_FLOAT: u32 = 0x140b;
pub const GL_UNSIGNED_INT_24_8: u32 = 0x84fa;
pub const GL_UNSIGNED_INT_2_10_10_10_REV: u32 = 0x8368;
pub const GL_RED: u32 = 0x1903;
pub const GL_RG: u32 = 0x8227;
pub const GL_RGB: u32 = 0x1907;
pub const GL_RGBA: u32 = 0x1908;
pub const GL_DEPTH_COMPONENT: u32 = 0x1902;
pub const GL_DEPTH_STENCIL: u32 = 0x84f9;
pub const GL_RGBA8: u32 = 0x8058;
pub const GL_R8: u32 = 0x8229;
pub const GL_RG8: u32 = 0x822b;
pub const GL_RGB8: u32 = 0x8051;
pub const GL_RGB10_A2: u32 = 0x8059;
pub const GL_RGBA8_SNORM: u32 = 0x8f97;
pub const GL_R16F: u32 = 0x822d;
pub const GL_RG16F: u32 = 0x822f;
pub const GL_RGBA16F: u32 = 0x881a;
pub const GL_R32F: u32 = 0x822e;
pub const GL_RG32F: u32 = 0x8230;
pub const GL_RGBA32F: u32 = 0x8814;
pub const GL_DEPTH_COMPONENT16: u32 = 0x81a5;
pub const GL_DEPTH_COMPONENT24: u32 = 0x81a6;
pub const GL_DEPTH24_STENCIL8: u32 = 0x88f0;
pub const GL_DEPTH_COMPONENT32F: u32 = 0x8cac;
// EXT_texture_compression_s3tc / WEBGL_compressed_texture_s3tc.
pub const GL_COMPRESSED_RGBA_S3TC_DXT1_EXT: u32 = 0x83f1;
pub const GL_COMPRESSED_RGBA_S3TC_DXT3_EXT: u32 = 0x83f2;
pub const GL_COMPRESSED_RGBA_S3TC_DXT5_EXT: u32 = 0x83f3;

/// How the shader completes a texture's missing channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixup {
    None,
    /// One channel: (r, 1, 1, 1).
    R,
    /// Two channels: (r, g, 1, 1).
    Rg,
    /// Luminance in r (L8 as R8): (r, r, r, 1).
    L,
    /// Luminance in r, alpha in g (A8L8 as RG8): (r, r, r, g).
    La,
    /// Alpha in r (A8 as R8): (0, 0, 0, r).
    A,
}

impl Fixup {
    /// The fixup as the shader keys carry it (glsl::PsKey, ffp stages): 0 none.
    pub fn code(self) -> u8 {
        match self {
            Fixup::None => 0,
            Fixup::R => 1,
            Fixup::Rg => 2,
            Fixup::L => 3,
            Fixup::La => 4,
            Fixup::A => 5,
        }
    }
}

/// The GLSL completing a sampled vec4 `e` per a fixup code (Fixup::code).
pub fn fixup_glsl(code: u8, e: &str) -> String {
    match code {
        1 => format!("vec4(({e}).r, 1.0, 1.0, 1.0)"),
        2 => format!("vec4(({e}).rg, 1.0, 1.0)"),
        3 => format!("vec4(({e}).rrr, 1.0)"),
        4 => format!("({e}).rrrg"),
        5 => format!("vec4(0.0, 0.0, 0.0, ({e}).r)"),
        _ => e.to_string(),
    }
}

/// A format's GL storage: internal format, upload format and type, bytes per uploaded texel,
/// and the conversion from Direct3D's texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlFormat {
    pub internal: u32,
    pub format: u32,
    pub ty: u32,
    pub bytes: u32,
    pub convert: Convert,
    pub fixup: Fixup,
    pub depth: bool,
    /// Has a stencil part (depth formats).
    pub stencil: bool,
}

/// Conversions from Direct3D's texel layout (little-endian words) to the upload layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Convert {
    /// Bytes as they are.
    Copy,
    /// B, G, R, A bytes to R, G, B, A.
    Bgra,
    /// B, G, R, X bytes to R, G, B.
    Bgrx,
    /// R8G8B8 (B, G, R bytes) to R, G, B.
    Bgr,
    /// X8B8G8R8 (R, G, B, X bytes) to R, G, B.
    Rgbx,
    R5G6B5,
    X1R5G5B5,
    A1R5G5B5,
    A4R4G4B4,
    X4R4G4B4,
    R3G3B2,
    A8R3G3B2,
    A8,
    L8,
    A8L8,
    A4L4,
    L16,
    /// Through the palette (P8, A8P8).
    P8,
    A8P8,
    A2R10G10B10,
    /// G16R16 and A16B16G16R16 (unsigned 16-bit) to 8 bits.
    G16R16,
    A16B16G16R16,
    /// V8U8 / L6V5U5 / X8L8V8U8 / V16U16: signed, to RGBA8_SNORM.
    V8U8,
    L6V5U5,
    X8L8V8U8,
    V16U16,
    Dxt1,
    Dxt3,
    Dxt5,
    /// Compressed blocks uploaded as they are (`gl_format_s3tc`; `bytes` is the block size).
    Blocks,
    /// Depth formats: not uploaded from the CPU (their contents come from rendering).
    None,
}

const fn gl(internal: u32, format: u32, ty: u32, bytes: u32, convert: Convert) -> GlFormat {
    GlFormat {
        internal,
        format,
        ty,
        bytes,
        convert,
        fixup: Fixup::None,
        depth: false,
        stencil: false,
    }
}

const RGBA8: (u32, u32, u32, u32) = (GL_RGBA8, GL_RGBA, GL_UNSIGNED_BYTE, 4);
const RGB8: (u32, u32, u32, u32) = (GL_RGB8, GL_RGB, GL_UNSIGNED_BYTE, 3);

/// The GL storage of a Direct3D format, or None if it isn't supported.
pub fn gl_format(format: u32) -> Option<GlFormat> {
    use fmt::*;
    let rgba = |c| gl(RGBA8.0, RGBA8.1, RGBA8.2, RGBA8.3, c);
    let rgb = |c| gl(RGB8.0, RGB8.1, RGB8.2, RGB8.3, c);
    let snorm = |c| gl(GL_RGBA8_SNORM, GL_RGBA, GL_BYTE, 4, c);
    let depth = |internal, format, ty, bytes, stencil| GlFormat {
        depth: true,
        stencil,
        ..gl(internal, format, ty, bytes, Convert::None)
    };
    Some(match format {
        A8R8G8B8 => rgba(Convert::Bgra),
        X8R8G8B8 => rgb(Convert::Bgrx),
        A8B8G8R8 => rgba(Convert::Copy),
        X8B8G8R8 => rgb(Convert::Rgbx),
        R8G8B8 => rgb(Convert::Bgr),
        R5G6B5 => rgb(Convert::R5G6B5),
        X1R5G5B5 => rgb(Convert::X1R5G5B5),
        A1R5G5B5 => rgba(Convert::A1R5G5B5),
        A4R4G4B4 => rgba(Convert::A4R4G4B4),
        X4R4G4B4 => rgb(Convert::X4R4G4B4),
        R3G3B2 => rgb(Convert::R3G3B2),
        A8R3G3B2 => rgba(Convert::A8R3G3B2),
        A8 => rgba(Convert::A8),
        L8 => rgba(Convert::L8),
        A8L8 => rgba(Convert::A8L8),
        A4L4 => rgba(Convert::A4L4),
        L16 => rgba(Convert::L16),
        P8 => rgba(Convert::P8),
        A8P8 => rgba(Convert::A8P8),
        A2B10G10R10 => gl(
            GL_RGB10_A2,
            GL_RGBA,
            GL_UNSIGNED_INT_2_10_10_10_REV,
            4,
            Convert::Copy,
        ),
        A2R10G10B10 => gl(
            GL_RGB10_A2,
            GL_RGBA,
            GL_UNSIGNED_INT_2_10_10_10_REV,
            4,
            Convert::A2R10G10B10,
        ),
        G16R16 => rgba(Convert::G16R16),
        A16B16G16R16 => rgba(Convert::A16B16G16R16),
        V8U8 => snorm(Convert::V8U8),
        L6V5U5 => snorm(Convert::L6V5U5),
        X8L8V8U8 => snorm(Convert::X8L8V8U8),
        Q8W8V8U8 => snorm(Convert::Copy),
        V16U16 => snorm(Convert::V16U16),
        DXT1 => rgba(Convert::Dxt1),
        DXT2 | DXT3 => rgba(Convert::Dxt3),
        DXT4 | DXT5 => rgba(Convert::Dxt5),
        R16F => GlFormat {
            fixup: Fixup::R,
            ..gl(GL_R16F, GL_RED, GL_HALF_FLOAT, 2, Convert::Copy)
        },
        G16R16F => GlFormat {
            fixup: Fixup::Rg,
            ..gl(GL_RG16F, GL_RG, GL_HALF_FLOAT, 4, Convert::Copy)
        },
        A16B16G16R16F => gl(GL_RGBA16F, GL_RGBA, GL_HALF_FLOAT, 8, Convert::Copy),
        R32F => GlFormat {
            fixup: Fixup::R,
            ..gl(GL_R32F, GL_RED, GL_FLOAT, 4, Convert::Copy)
        },
        G32R32F => GlFormat {
            fixup: Fixup::Rg,
            ..gl(GL_RG32F, GL_RG, GL_FLOAT, 8, Convert::Copy)
        },
        A32B32G32R32F => gl(GL_RGBA32F, GL_RGBA, GL_FLOAT, 16, Convert::Copy),
        D16 | D16_LOCKABLE => depth(
            GL_DEPTH_COMPONENT16,
            GL_DEPTH_COMPONENT,
            GL_UNSIGNED_SHORT,
            2,
            false,
        ),
        D24S8 | D24X8 | D24X4S4 | D15S1 | D24FS8 | INTZ => depth(
            GL_DEPTH24_STENCIL8,
            GL_DEPTH_STENCIL,
            GL_UNSIGNED_INT_24_8,
            4,
            true,
        ),
        // D3DFMT_D32 is a fixed-point unorm depth format (GL_DEPTH_COMPONENT24 in GLES 3.00 /
        // WebGL2) so glPolygonOffset depth bias is linear across [0, 1] rather than float ULP-scaled
        // (Wine: dlls/d3d9/tests/visual.c test_depthbias).
        D32 => depth(
            GL_DEPTH_COMPONENT24,
            GL_DEPTH_COMPONENT,
            GL_UNSIGNED_INT,
            4,
            false,
        ),
        D32F_LOCKABLE => depth(
            GL_DEPTH_COMPONENT32F,
            GL_DEPTH_COMPONENT,
            GL_FLOAT,
            4,
            false,
        ),
        _ => return None,
    })
}

/// The one- and two-channel formats stored as they are, R8 and RG8, with the shader completing
/// the channels (Fixup), rather than expanded to RGBA8: L8 and A8 take a quarter of the GL
/// memory, A8L8 half. For sampled textures only: as render targets they'd be written as red and
/// green. None for other formats.
pub fn gl_format_compact(format: u32) -> Option<GlFormat> {
    use fmt::*;
    let (internal, format_, bytes, fixup) = match format {
        L8 => (GL_R8, GL_RED, 1, Fixup::L),
        A8 => (GL_R8, GL_RED, 1, Fixup::A),
        A8L8 => (GL_RG8, GL_RG, 2, Fixup::La),
        _ => return None,
    };
    Some(GlFormat {
        fixup,
        ..gl(internal, format_, GL_UNSIGNED_BYTE, bytes, Convert::Copy)
    })
}

/// The GL storage of a DXT format as S3TC blocks, uploaded as they are (the context must have
/// S3TC). DXT1 keeps its punch-through alpha (RGBA_DXT1: index 3 of a three-color block is
/// transparent black, as in Direct3D); DXT2 and DXT4 (premultiplied) are stored as DXT3 and
/// DXT5, as the decoder does. GL takes the levels as Direct3D lays them out: rows of 4x4 blocks,
/// tightly packed, a level under 4x4 one block.
pub fn gl_format_s3tc(format: u32) -> Option<GlFormat> {
    use fmt::*;
    let (internal, bytes) = match format {
        DXT1 => (GL_COMPRESSED_RGBA_S3TC_DXT1_EXT, 8),
        DXT2 | DXT3 => (GL_COMPRESSED_RGBA_S3TC_DXT3_EXT, 16),
        DXT4 | DXT5 => (GL_COMPRESSED_RGBA_S3TC_DXT5_EXT, 16),
        _ => return None,
    };
    Some(gl(internal, internal, 0, bytes, Convert::Blocks))
}

/// Bytes of a `width` x `height` level stored as `f` (blocks of 4x4 for compressed storage).
pub fn level_bytes(f: &GlFormat, width: u32, height: u32) -> u64 {
    let (w, h) = (width.max(1) as u64, height.max(1) as u64);
    if f.convert == Convert::Blocks {
        w.div_ceil(4) * h.div_ceil(4) * f.bytes as u64
    } else {
        w * h * f.bytes as u64
    }
}

fn expand5(v: u32) -> u8 {
    ((v << 3) | (v >> 2)) as u8
}
fn expand6(v: u32) -> u8 {
    ((v << 2) | (v >> 4)) as u8
}
fn expand4(v: u32) -> u8 {
    (v * 17) as u8
}
fn expand3(v: u32) -> u8 {
    ((v << 5) | (v << 2) | (v >> 1)) as u8
}
fn expand2(v: u32) -> u8 {
    (v * 85) as u8
}

/// RGB of a 565 color.
fn rgb565(c: u32) -> [u8; 3] {
    [
        expand5((c >> 11) & 31),
        expand6((c >> 5) & 63),
        expand5(c & 31),
    ]
}

/// Decode one DXT1 color block (8 bytes) into 16 RGBA texels. `alpha`: DXT1's punch-through
/// transparency (black for index 3 when color0 <= color1); DXT2-5 always use four colors.
fn dxt_colors(b: &[u8], out: &mut [[u8; 4]; 16], dxt1: bool) {
    let c0 = u16::from_le_bytes([b[0], b[1]]) as u32;
    let c1 = u16::from_le_bytes([b[2], b[3]]) as u32;
    let (p0, p1) = (rgb565(c0), rgb565(c1));
    let mut pal = [[0u8; 4]; 4];
    pal[0] = [p0[0], p0[1], p0[2], 255];
    pal[1] = [p1[0], p1[1], p1[2], 255];
    let mix = |a: u8, b: u8, wa: u32, wb: u32, d: u32| ((a as u32 * wa + b as u32 * wb) / d) as u8;
    if c0 > c1 || !dxt1 {
        for k in 0..3 {
            pal[2][k] = mix(p0[k], p1[k], 2, 1, 3);
            pal[3][k] = mix(p0[k], p1[k], 1, 2, 3);
        }
        pal[2][3] = 255;
        pal[3][3] = 255;
    } else {
        for k in 0..3 {
            pal[2][k] = mix(p0[k], p1[k], 1, 1, 2);
        }
        pal[2][3] = 255;
        pal[3] = [0, 0, 0, 0];
    }
    let idx = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    for (i, t) in out.iter_mut().enumerate() {
        *t = pal[((idx >> (2 * i)) & 3) as usize];
    }
}

/// DXT5's interpolated alpha block (8 bytes) into the texels' alpha.
fn dxt5_alpha(b: &[u8], out: &mut [[u8; 4]; 16]) {
    let (a0, a1) = (b[0] as u32, b[1] as u32);
    let mut pal = [0u8; 8];
    pal[0] = a0 as u8;
    pal[1] = a1 as u8;
    if a0 > a1 {
        for i in 1..7 {
            pal[i + 1] = (((7 - i as u32) * a0 + i as u32 * a1) / 7) as u8;
        }
    } else {
        for i in 1..5 {
            pal[i + 1] = (((5 - i as u32) * a0 + i as u32 * a1) / 5) as u8;
        }
        pal[6] = 0;
        pal[7] = 255;
    }
    let mut bits = 0u64;
    for k in 0..6 {
        bits |= (b[2 + k] as u64) << (8 * k);
    }
    for (i, t) in out.iter_mut().enumerate() {
        t[3] = pal[((bits >> (3 * i)) & 7) as usize];
    }
}

/// DXT3's explicit 4-bit alpha (8 bytes).
fn dxt3_alpha(b: &[u8], out: &mut [[u8; 4]; 16]) {
    for (i, t) in out.iter_mut().enumerate() {
        let v = (b[i / 2] >> (4 * (i % 2))) & 15;
        t[3] = v * 17;
    }
}

/// Decode a DXT image of `width` x `height` (rows of 4x4 blocks, `pitch` bytes apart) to RGBA8.
pub fn decode_dxt(src: &[u8], pitch: usize, width: u32, height: u32, kind: Convert) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; w * h * 4];
    let block = if kind == Convert::Dxt1 { 8 } else { 16 };
    let mut texels = [[0u8; 4]; 16];
    for by in 0..h.div_ceil(4) {
        for bx in 0..w.div_ceil(4) {
            let at = by * pitch + bx * block;
            let Some(b) = src.get(at..at + block) else {
                return out;
            };
            match kind {
                Convert::Dxt1 => dxt_colors(b, &mut texels, true),
                Convert::Dxt3 => {
                    dxt_colors(&b[8..], &mut texels, false);
                    dxt3_alpha(b, &mut texels);
                }
                _ => {
                    dxt_colors(&b[8..], &mut texels, false);
                    dxt5_alpha(b, &mut texels);
                }
            }
            for (i, t) in texels.iter().enumerate() {
                let (x, y) = (bx * 4 + i % 4, by * 4 + i / 4);
                if x < w && y < h {
                    out[(y * w + x) * 4..][..4].copy_from_slice(t);
                }
            }
        }
    }
    out
}

/// Convert a `width` x `height` image of format `f` (rows `pitch` bytes apart) into tightly
/// packed upload data. `palette`: 256 PALETTEENTRY (R, G, B, flags/alpha) for P8.
pub fn convert(
    f: &GlFormat,
    src: &[u8],
    pitch: usize,
    width: u32,
    height: u32,
    palette: &[[u8; 4]; 256],
) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    match f.convert {
        Convert::Dxt1 | Convert::Dxt3 | Convert::Dxt5 => {
            return decode_dxt(src, pitch, width, height, f.convert);
        }
        Convert::Blocks => {
            let rows = height.max(1).div_ceil(4) as usize;
            let row = width.max(1).div_ceil(4) as usize * f.bytes as usize;
            let mut out = Vec::with_capacity(rows * row);
            for y in 0..rows {
                out.extend_from_slice(&src[y * pitch..][..row]);
            }
            return out;
        }
        Convert::None => return Vec::new(),
        _ => {}
    }
    let in_bpp = match f.convert {
        Convert::Copy => f.bytes as usize,
        Convert::Bgra | Convert::Bgrx | Convert::Rgbx | Convert::A2R10G10B10 => 4,
        Convert::G16R16 | Convert::V16U16 | Convert::X8L8V8U8 => 4,
        Convert::A16B16G16R16 => 8,
        Convert::Bgr => 3,
        Convert::A8 | Convert::L8 | Convert::A4L4 | Convert::P8 | Convert::R3G3B2 => 1,
        _ => 2,
    };
    let out_bpp = f.bytes as usize;
    let mut out = vec![0u8; w * h * out_bpp];
    for y in 0..h {
        let Some(row) = src.get(y * pitch..y * pitch + w * in_bpp) else {
            break;
        };
        let dst = &mut out[y * w * out_bpp..][..w * out_bpp];
        if f.convert == Convert::Copy {
            dst.copy_from_slice(row);
            continue;
        }
        for x in 0..w {
            let s = &row[x * in_bpp..][..in_bpp];
            let d = &mut dst[x * out_bpp..][..out_bpp];
            let w16 = |k: usize| u16::from_le_bytes([s[2 * k], s[2 * k + 1]]) as u32;
            match f.convert {
                Convert::Bgra => d.copy_from_slice(&[s[2], s[1], s[0], s[3]]),
                Convert::Bgrx | Convert::Bgr => d.copy_from_slice(&[s[2], s[1], s[0]]),
                Convert::Rgbx => d.copy_from_slice(&[s[0], s[1], s[2]]),
                Convert::R5G6B5 => d.copy_from_slice(&rgb565(w16(0))),
                Convert::X1R5G5B5 | Convert::A1R5G5B5 => {
                    let c = w16(0);
                    let rgb = [
                        expand5((c >> 10) & 31),
                        expand5((c >> 5) & 31),
                        expand5(c & 31),
                    ];
                    d[..3].copy_from_slice(&rgb);
                    if out_bpp == 4 {
                        d[3] = if c & 0x8000 != 0 { 255 } else { 0 };
                    }
                }
                Convert::A4R4G4B4 | Convert::X4R4G4B4 => {
                    let c = w16(0);
                    d[0] = expand4((c >> 8) & 15);
                    d[1] = expand4((c >> 4) & 15);
                    d[2] = expand4(c & 15);
                    if out_bpp == 4 {
                        d[3] = expand4(c >> 12);
                    }
                }
                Convert::R3G3B2 | Convert::A8R3G3B2 => {
                    let c = s[0] as u32;
                    d[0] = expand3((c >> 5) & 7);
                    d[1] = expand3((c >> 2) & 7);
                    d[2] = expand2(c & 3);
                    if out_bpp == 4 {
                        d[3] = if in_bpp == 2 { s[1] } else { 255 };
                    }
                }
                Convert::A8 => d.copy_from_slice(&[0, 0, 0, s[0]]),
                Convert::L8 => d.copy_from_slice(&[s[0], s[0], s[0], 255]),
                Convert::A8L8 => d.copy_from_slice(&[s[0], s[0], s[0], s[1]]),
                Convert::A4L4 => {
                    let l = expand4(s[0] as u32 & 15);
                    d.copy_from_slice(&[l, l, l, expand4(s[0] as u32 >> 4)]);
                }
                Convert::L16 => d.copy_from_slice(&[s[1], s[1], s[1], 255]),
                Convert::P8 => d.copy_from_slice(&palette[s[0] as usize]),
                Convert::A8P8 => {
                    let p = palette[s[0] as usize];
                    d.copy_from_slice(&[p[0], p[1], p[2], s[1]]);
                }
                Convert::A2R10G10B10 => {
                    // To A2B10G10R10: swap the red and blue fields.
                    let c = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                    let (b, g, r, a) = (c & 0x3ff, (c >> 10) & 0x3ff, (c >> 20) & 0x3ff, c >> 30);
                    let o = r | g << 10 | b << 20 | a << 30;
                    d.copy_from_slice(&o.to_le_bytes());
                }
                Convert::G16R16 => d.copy_from_slice(&[s[1], s[3], 255, 255]),
                Convert::A16B16G16R16 => d.copy_from_slice(&[s[1], s[3], s[5], s[7]]),
                Convert::V8U8 => d.copy_from_slice(&[s[0], s[1], 127, 127]),
                Convert::L6V5U5 => {
                    // U and V are signed 5-bit (-16..=15), L unsigned 6-bit (0..=63).
                    // Clamp before casting to i8 so -16 (-16 * 127 / 15 = -135) saturates to -128
                    // instead of wrapping to +121 (Wine: dlls/d3d9/tests/visual.c:20850).
                    let c = w16(0);
                    let sx5 = |v: u32| {
                        ((((v as i32) << 27) >> 27) * 127 / 15).clamp(-128, 127) as i8 as u8
                    };
                    let l = ((c >> 10) & 63) * 127 / 63;
                    d.copy_from_slice(&[sx5(c & 31), sx5((c >> 5) & 31), l as u8, 127]);
                }
                Convert::X8L8V8U8 => d.copy_from_slice(&[s[0], s[1], s[2] >> 1, 127]),
                Convert::V16U16 => d.copy_from_slice(&[s[1], s[3], 127, 127]),
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAY: [[u8; 4]; 256] = [[0; 4]; 256];

    #[test]
    fn bgra_and_x8() {
        let src = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let f = gl_format(fmt::A8R8G8B8).unwrap();
        assert_eq!(convert(&f, &src, 8, 2, 1, &GRAY), [3, 2, 1, 4, 7, 6, 5, 8]);
        let f = gl_format(fmt::X8R8G8B8).unwrap();
        assert_eq!(f.internal, GL_RGB8);
        assert_eq!(convert(&f, &src, 8, 2, 1, &GRAY), [3, 2, 1, 7, 6, 5]);
    }

    #[test]
    fn pitch_is_respected() {
        // Two rows of one texel, 8 bytes apart.
        let src = [10u8, 20, 30, 40, 0, 0, 0, 0, 50, 60, 70, 80];
        let f = gl_format(fmt::A8R8G8B8).unwrap();
        assert_eq!(
            convert(&f, &src, 8, 1, 2, &GRAY),
            [30, 20, 10, 40, 70, 60, 50, 80]
        );
    }

    #[test]
    fn packed_16_bit() {
        let f = gl_format(fmt::R5G6B5).unwrap();
        // Pure red, pure green.
        let src = [0x00u8, 0xf8, 0xe0, 0x07];
        assert_eq!(convert(&f, &src, 4, 2, 1, &GRAY), [255, 0, 0, 0, 255, 0]);
        let f = gl_format(fmt::A1R5G5B5).unwrap();
        let src = 0x801fu16.to_le_bytes(); // opaque blue
        assert_eq!(convert(&f, &src, 2, 1, 1, &GRAY), [0, 0, 255, 255]);
        let f = gl_format(fmt::A4R4G4B4).unwrap();
        let src = 0x8f40u16.to_le_bytes();
        assert_eq!(convert(&f, &src, 2, 1, 1, &GRAY), [255, 68, 0, 136]);
    }

    #[test]
    fn palette_and_luminance() {
        let mut pal = [[0u8; 4]; 256];
        pal[7] = [9, 8, 7, 200];
        let f = gl_format(fmt::P8).unwrap();
        assert_eq!(convert(&f, &[7], 1, 1, 1, &pal), [9, 8, 7, 200]);
        let f = gl_format(fmt::A8L8).unwrap();
        assert_eq!(convert(&f, &[100, 50], 2, 1, 1, &pal), [100, 100, 100, 50]);
        let f = gl_format(fmt::A8).unwrap();
        assert_eq!(convert(&f, &[77], 1, 1, 1, &pal), [0, 0, 0, 77]);
        let f = gl_format(fmt::L8).unwrap();
        assert_eq!(convert(&f, &[77], 1, 1, 1, &pal), [77, 77, 77, 255]);
    }

    /// L8, A8 and A8L8 stored compact: the bytes as they are, one or two per texel.
    #[test]
    fn compact_luminance_copies() {
        let f = gl_format_compact(fmt::A8L8).unwrap();
        assert_eq!(
            (f.internal, f.format, f.bytes, f.fixup),
            (GL_RG8, GL_RG, 2, Fixup::La)
        );
        // Two texels of a 3-byte pitch row each (pitch padding dropped).
        let src = [100, 50, 7, 101, 51, 8];
        assert_eq!(convert(&f, &src, 3, 1, 2, &GRAY), [100, 50, 101, 51]);
        let f = gl_format_compact(fmt::L8).unwrap();
        assert_eq!(convert(&f, &[77, 78], 2, 2, 1, &GRAY), [77, 78]);
        assert_eq!(f.fixup, Fixup::L);
        assert_eq!(gl_format_compact(fmt::A8).unwrap().fixup, Fixup::A);
        assert!(gl_format_compact(fmt::A8R8G8B8).is_none());
        assert_eq!(fixup_glsl(4, "t"), "(t).rrrg");
    }

    #[test]
    fn a2r10g10b10_swaps_red_and_blue() {
        let f = gl_format(fmt::A2R10G10B10).unwrap();
        let c: u32 = 3 << 30 | 0x3ff << 20 | 0x155 << 10 | 1;
        let out = convert(&f, &c.to_le_bytes(), 4, 1, 1, &GRAY);
        let o = u32::from_le_bytes(out.try_into().unwrap());
        assert_eq!(o, 3 << 30 | 1 << 20 | 0x155 << 10 | 0x3ff);
    }

    #[test]
    fn dxt1_four_and_three_colors() {
        // color0 = red (0xf800) > color1 = blue (0x001f): four colors. Indices: texel i gets
        // index i % 4.
        let idx: u32 = (0..16).map(|i| (i % 4) << (2 * i)).sum();
        let mut b = vec![0x00, 0xf8, 0x1f, 0x00];
        b.extend_from_slice(&idx.to_le_bytes());
        let out = decode_dxt(&b, 8, 4, 4, Convert::Dxt1);
        assert_eq!(&out[0..4], &[255, 0, 0, 255]);
        assert_eq!(&out[4..8], &[0, 0, 255, 255]);
        assert_eq!(&out[8..12], &[170, 0, 85, 255]); // 2/3 red + 1/3 blue
        assert_eq!(&out[12..16], &[85, 0, 170, 255]);
        // color0 <= color1: three colors and transparent black.
        let mut b = vec![0x1f, 0x00, 0x00, 0xf8];
        b.extend_from_slice(&idx.to_le_bytes());
        let out = decode_dxt(&b, 8, 4, 4, Convert::Dxt1);
        assert_eq!(&out[8..12], &[127, 0, 127, 255]);
        assert_eq!(&out[12..16], &[0, 0, 0, 0]);
    }

    #[test]
    fn dxt1_partial_block_and_pitch() {
        // A 2x2 image is one block; only its top-left 2x2 texels are kept.
        let b = [0xff, 0xff, 0, 0, 0, 0, 0, 0];
        let out = decode_dxt(&b, 8, 2, 2, Convert::Dxt1);
        assert_eq!(out.len(), 16);
        assert!(out.iter().all(|&v| v == 255));
    }

    #[test]
    fn dxt3_and_dxt5_alpha() {
        // DXT3: alpha nibbles 0..15 in texel order.
        let mut b: Vec<u8> = (0..8).map(|i| (2 * i) | ((2 * i + 1) << 4)).collect();
        b.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]);
        let out = decode_dxt(&b, 16, 4, 4, Convert::Dxt3);
        for i in 0..16 {
            assert_eq!(out[i * 4 + 3], i as u8 * 17);
            assert_eq!(out[i * 4], 255);
        }
        // DXT5: a0 = 255, a1 = 0 (eight alphas); texel i has index i % 8.
        let bits: u64 = (0..16).map(|i| ((i % 8) as u64) << (3 * i)).sum();
        let mut b = vec![255u8, 0];
        b.extend_from_slice(&bits.to_le_bytes()[..6]);
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        let out = decode_dxt(&b, 16, 4, 4, Convert::Dxt5);
        let want = [255u8, 0, 218, 182, 145, 109, 72, 36];
        for i in 0..16 {
            assert_eq!(out[i * 4 + 3], want[i % 8], "texel {i}");
        }
        // a0 <= a1: six alphas, then 0 and 255.
        let mut b = vec![0u8, 255];
        b.extend_from_slice(&bits.to_le_bytes()[..6]);
        b.extend_from_slice(&[0; 8]);
        let out = decode_dxt(&b, 16, 4, 4, Convert::Dxt5);
        assert_eq!(out[6 * 4 + 3], 0);
        assert_eq!(out[7 * 4 + 3], 255);
        assert_eq!(out[2 * 4 + 3], 51);
    }

    #[test]
    fn float_formats_keep_bytes() {
        let f = gl_format(fmt::R16F).unwrap();
        assert_eq!(f.fixup, Fixup::R);
        let src = [0x00u8, 0x3c, 0x00, 0x38];
        assert_eq!(convert(&f, &src, 4, 2, 1, &GRAY), src);
        assert!(gl_format(fmt::D24S8).unwrap().depth);
    }

    #[test]
    fn s3tc_blocks_as_they_are() {
        let f = gl_format_s3tc(fmt::DXT1).unwrap();
        assert_eq!((f.internal, f.bytes), (GL_COMPRESSED_RGBA_S3TC_DXT1_EXT, 8));
        assert_eq!(
            gl_format_s3tc(fmt::DXT4).unwrap().internal,
            GL_COMPRESSED_RGBA_S3TC_DXT5_EXT
        );
        assert!(gl_format_s3tc(fmt::A8R8G8B8).is_none());
        // 8x8 DXT1: two rows of two blocks, copied row by row from a wider pitch.
        let src: Vec<u8> = (0..48).collect();
        let out = convert(&f, &src, 24, 8, 8, &GRAY);
        assert_eq!(out.len(), 32);
        assert_eq!(&out[..16], &src[..16]);
        assert_eq!(&out[16..], &src[24..40]);
        // Levels under 4x4 are one block; sizes that aren't multiples of 4 round up.
        let f5 = gl_format_s3tc(fmt::DXT5).unwrap();
        assert_eq!(level_bytes(&f5, 2, 1), 16);
        assert_eq!(level_bytes(&f5, 0, 0), 16);
        assert_eq!(level_bytes(&f, 6, 10), 2 * 3 * 8);
        assert_eq!(
            level_bytes(&gl_format(fmt::DXT1).unwrap(), 6, 10),
            6 * 10 * 4
        );
        assert_eq!(convert(&f5, &src[..16], 16, 1, 1, &GRAY), &src[..16]);
    }
}
