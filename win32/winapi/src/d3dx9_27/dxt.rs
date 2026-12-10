// SPDX-License-Identifier: MIT AND LGPL-2.1-or-later
// provenance: other-MIT bcdec.h stb_dxt.h (MIT)
// The DXT coders of bcdec and stb_dxt as Wine carries them (MIT), with Wine's alpha-block
// tweak (LGPL). See NOTICE and doc/LICENSING.md.
// bcdec.h v0.96 (MIT; or the Unlicense):
//   Copyright (c) 2022 Sergii Kudlai
// stb_dxt.h v1.12 (MIT; or public domain):
//   Copyright (c) 2017 Sean Barrett
// Wine dlls/d3dx9_36/stb_dxt.h (the tweak).
// The MIT permission notice: LICENSES/MIT.txt. The tweak derived from Wine is under the
// GNU Lesser General Public License, version 2.1 or later (LICENSES/LGPL-2.1-or-later.txt).

//! DXT (BC1-3) blocks for D3DXLoadSurfaceFromMemory and friends, as Wine codes them:
//! decoding is bcdec's (Wine dlls/d3dx9_36/bcdec.h bcdec_bc1/bc2/bc3, MIT, by Sergii Kudlai),
//! encoding stb_dxt's (Wine dlls/d3dx9_36/stb_dxt.h stb_compress_dxt_block, MIT/public domain,
//! by Sean Barrett, with Wine's tweak to the alpha block and without STB_DXT_USE_ROUNDING_BIAS
//! or STB_DXT_HIGHQUAL, as Wine includes it). The same integer and f32 operations in the same
//! order, so blocks match Wine's byte for byte.
//!
//! A block of pixels is 16 RGBA8 pixels, row by row (R8G8B8A8_UNORM, as Wine's block_buf).

// provenance-begin: other-MIT stb_dxt.h v1.12 (as carried in Wine dlls/d3dx9_36/stb_dxt.h) stb__OMatch5/6 (line 95-) and stb__midpoints5/6 (line 369-) (MIT)
#[rustfmt::skip]
const OMATCH5: [[u8; 2]; 256] = [
    [0, 0], [0, 0], [0, 1], [0, 1], [1, 0], [1, 0], [1, 0], [1, 1],
    [1, 1], [1, 1], [1, 2], [0, 4], [2, 1], [2, 1], [2, 1], [2, 2],
    [2, 2], [2, 2], [2, 3], [1, 5], [3, 2], [3, 2], [4, 0], [3, 3],
    [3, 3], [3, 3], [3, 4], [3, 4], [3, 4], [3, 5], [4, 3], [4, 3],
    [5, 2], [4, 4], [4, 4], [4, 5], [4, 5], [5, 4], [5, 4], [5, 4],
    [6, 3], [5, 5], [5, 5], [5, 6], [4, 8], [6, 5], [6, 5], [6, 5],
    [6, 6], [6, 6], [6, 6], [6, 7], [5, 9], [7, 6], [7, 6], [8, 4],
    [7, 7], [7, 7], [7, 7], [7, 8], [7, 8], [7, 8], [7, 9], [8, 7],
    [8, 7], [9, 6], [8, 8], [8, 8], [8, 9], [8, 9], [9, 8], [9, 8],
    [9, 8], [10, 7], [9, 9], [9, 9], [9, 10], [8, 12], [10, 9], [10, 9],
    [10, 9], [10, 10], [10, 10], [10, 10], [10, 11], [9, 13], [11, 10], [11, 10],
    [12, 8], [11, 11], [11, 11], [11, 11], [11, 12], [11, 12], [11, 12], [11, 13],
    [12, 11], [12, 11], [13, 10], [12, 12], [12, 12], [12, 13], [12, 13], [13, 12],
    [13, 12], [13, 12], [14, 11], [13, 13], [13, 13], [13, 14], [12, 16], [14, 13],
    [14, 13], [14, 13], [14, 14], [14, 14], [14, 14], [14, 15], [13, 17], [15, 14],
    [15, 14], [16, 12], [15, 15], [15, 15], [15, 15], [15, 16], [15, 16], [15, 16],
    [15, 17], [16, 15], [16, 15], [17, 14], [16, 16], [16, 16], [16, 17], [16, 17],
    [17, 16], [17, 16], [17, 16], [18, 15], [17, 17], [17, 17], [17, 18], [16, 20],
    [18, 17], [18, 17], [18, 17], [18, 18], [18, 18], [18, 18], [18, 19], [17, 21],
    [19, 18], [19, 18], [20, 16], [19, 19], [19, 19], [19, 19], [19, 20], [19, 20],
    [19, 20], [19, 21], [20, 19], [20, 19], [21, 18], [20, 20], [20, 20], [20, 21],
    [20, 21], [21, 20], [21, 20], [21, 20], [22, 19], [21, 21], [21, 21], [21, 22],
    [20, 24], [22, 21], [22, 21], [22, 21], [22, 22], [22, 22], [22, 22], [22, 23],
    [21, 25], [23, 22], [23, 22], [24, 20], [23, 23], [23, 23], [23, 23], [23, 24],
    [23, 24], [23, 24], [23, 25], [24, 23], [24, 23], [25, 22], [24, 24], [24, 24],
    [24, 25], [24, 25], [25, 24], [25, 24], [25, 24], [26, 23], [25, 25], [25, 25],
    [25, 26], [24, 28], [26, 25], [26, 25], [26, 25], [26, 26], [26, 26], [26, 26],
    [26, 27], [25, 29], [27, 26], [27, 26], [28, 24], [27, 27], [27, 27], [27, 27],
    [27, 28], [27, 28], [27, 28], [27, 29], [28, 27], [28, 27], [29, 26], [28, 28],
    [28, 28], [28, 29], [28, 29], [29, 28], [29, 28], [29, 28], [30, 27], [29, 29],
    [29, 29], [29, 30], [29, 30], [30, 29], [30, 29], [30, 29], [30, 30], [30, 30],
    [30, 30], [30, 31], [30, 31], [31, 30], [31, 30], [31, 30], [31, 31], [31, 31],
];
#[rustfmt::skip]
const OMATCH6: [[u8; 2]; 256] = [
    [0, 0], [0, 1], [1, 0], [1, 1], [1, 1], [1, 2], [2, 1], [2, 2],
    [2, 2], [2, 3], [3, 2], [3, 3], [3, 3], [3, 4], [4, 3], [4, 4],
    [4, 4], [4, 5], [5, 4], [5, 5], [5, 5], [5, 6], [6, 5], [6, 6],
    [6, 6], [6, 7], [7, 6], [7, 7], [7, 7], [7, 8], [8, 7], [8, 8],
    [8, 8], [8, 9], [9, 8], [9, 9], [9, 9], [9, 10], [10, 9], [10, 10],
    [10, 10], [10, 11], [11, 10], [8, 16], [11, 11], [11, 12], [12, 11], [9, 17],
    [12, 12], [12, 13], [13, 12], [11, 16], [13, 13], [13, 14], [14, 13], [12, 17],
    [14, 14], [14, 15], [15, 14], [14, 16], [15, 15], [15, 16], [16, 14], [16, 15],
    [17, 14], [16, 16], [16, 17], [17, 16], [18, 15], [17, 17], [17, 18], [18, 17],
    [20, 14], [18, 18], [18, 19], [19, 18], [21, 15], [19, 19], [19, 20], [20, 19],
    [20, 20], [20, 20], [20, 21], [21, 20], [21, 21], [21, 21], [21, 22], [22, 21],
    [22, 22], [22, 22], [22, 23], [23, 22], [23, 23], [23, 23], [23, 24], [24, 23],
    [24, 24], [24, 24], [24, 25], [25, 24], [25, 25], [25, 25], [25, 26], [26, 25],
    [26, 26], [26, 26], [26, 27], [27, 26], [24, 32], [27, 27], [27, 28], [28, 27],
    [25, 33], [28, 28], [28, 29], [29, 28], [27, 32], [29, 29], [29, 30], [30, 29],
    [28, 33], [30, 30], [30, 31], [31, 30], [30, 32], [31, 31], [31, 32], [32, 30],
    [32, 31], [33, 30], [32, 32], [32, 33], [33, 32], [34, 31], [33, 33], [33, 34],
    [34, 33], [36, 30], [34, 34], [34, 35], [35, 34], [37, 31], [35, 35], [35, 36],
    [36, 35], [36, 36], [36, 36], [36, 37], [37, 36], [37, 37], [37, 37], [37, 38],
    [38, 37], [38, 38], [38, 38], [38, 39], [39, 38], [39, 39], [39, 39], [39, 40],
    [40, 39], [40, 40], [40, 40], [40, 41], [41, 40], [41, 41], [41, 41], [41, 42],
    [42, 41], [42, 42], [42, 42], [42, 43], [43, 42], [40, 48], [43, 43], [43, 44],
    [44, 43], [41, 49], [44, 44], [44, 45], [45, 44], [43, 48], [45, 45], [45, 46],
    [46, 45], [44, 49], [46, 46], [46, 47], [47, 46], [46, 48], [47, 47], [47, 48],
    [48, 46], [48, 47], [49, 46], [48, 48], [48, 49], [49, 48], [50, 47], [49, 49],
    [49, 50], [50, 49], [52, 46], [50, 50], [50, 51], [51, 50], [53, 47], [51, 51],
    [51, 52], [52, 51], [52, 52], [52, 52], [52, 53], [53, 52], [53, 53], [53, 53],
    [53, 54], [54, 53], [54, 54], [54, 54], [54, 55], [55, 54], [55, 55], [55, 55],
    [55, 56], [56, 55], [56, 56], [56, 56], [56, 57], [57, 56], [57, 57], [57, 57],
    [57, 58], [58, 57], [58, 58], [58, 58], [58, 59], [59, 58], [59, 59], [59, 59],
    [59, 60], [60, 59], [60, 60], [60, 60], [60, 61], [61, 60], [61, 61], [61, 61],
    [61, 62], [62, 61], [62, 62], [62, 62], [62, 63], [63, 62], [63, 63], [63, 63],
];
#[rustfmt::skip]
#[allow(clippy::excessive_precision, clippy::approx_constant)]
const MIDPOINTS5: [f32; 32] = [
    0.015686, 0.047059, 0.078431, 0.111765, 0.145098, 0.176471, 0.207843, 0.241176,
    0.274510, 0.305882, 0.337255, 0.370588, 0.403922, 0.435294, 0.466667, 0.5,
    0.533333, 0.564706, 0.596078, 0.629412, 0.662745, 0.694118, 0.725490, 0.758824,
    0.792157, 0.823529, 0.854902, 0.888235, 0.921569, 0.952941, 0.984314, 1.0,
];
#[rustfmt::skip]
#[allow(clippy::excessive_precision, clippy::approx_constant)]
const MIDPOINTS6: [f32; 64] = [
    0.007843, 0.023529, 0.039216, 0.054902, 0.070588, 0.086275, 0.101961, 0.117647,
    0.133333, 0.149020, 0.164706, 0.180392, 0.196078, 0.211765, 0.227451, 0.245098,
    0.262745, 0.278431, 0.294118, 0.309804, 0.325490, 0.341176, 0.356863, 0.372549,
    0.388235, 0.403922, 0.419608, 0.435294, 0.450980, 0.466667, 0.482353, 0.500000,
    0.517647, 0.533333, 0.549020, 0.564706, 0.580392, 0.596078, 0.611765, 0.627451,
    0.643137, 0.658824, 0.674510, 0.690196, 0.705882, 0.721569, 0.737255, 0.754902,
    0.772549, 0.788235, 0.803922, 0.819608, 0.835294, 0.850980, 0.866667, 0.882353,
    0.898039, 0.913725, 0.929412, 0.945098, 0.960784, 0.976471, 0.992157, 1.0,
];
// provenance-end

/// 16 pixels of 4 bytes.
pub(super) type Block = [[u8; 4]; 16];

fn at<T: Copy + Default, const N: usize>(a: &[T; N], i: usize) -> T {
    a.get(i).copied().unwrap_or_default()
}

fn omatch(table: &[[u8; 2]; 256], v: i32, which: usize) -> u16 {
    let pair = table
        .get(usize::try_from(v).unwrap_or(0))
        .copied()
        .unwrap_or([0, 0]);
    u16::from(at(&pair, which))
}

// ---- decoding (bcdec) ----

// provenance-begin: other-MIT bcdec.h v0.96 (Wine dlls/d3dx9_36/bcdec.h) bcdec__color_block, bcdec__sharp_alpha_block, bcdec__smooth_alpha_block (MIT)
/// bcdec__color_block: the two 565 colours expanded to 888, the 4-colour mode (or, for BC1
/// with c0 <= c1, 3 colours and transparent black); 16 RGBA pixels.
fn color_block(block: &[u8], only_opaque: bool, out: &mut Block) {
    let word = |i: usize| u32::from(block.get(i).copied().unwrap_or(0));
    let c0 = word(0) | (word(1) << 8);
    let c1 = word(2) | (word(3) << 8);
    let expand = |c: u32| {
        let r = (((c >> 11) & 0x1f).wrapping_mul(527).wrapping_add(23)) >> 6;
        let g = (((c >> 5) & 0x3f).wrapping_mul(259).wrapping_add(33)) >> 6;
        let b = ((c & 0x1f).wrapping_mul(527).wrapping_add(23)) >> 6;
        [r, g, b]
    };
    let [r0, g0, b0] = expand(c0);
    let [r1, g1, b1] = expand(c1);
    let rgba = |r: u32, g: u32, b: u32| [r as u8, g as u8, b as u8, 0xff];
    let third = |a: u32, b: u32| {
        a.wrapping_mul(2)
            .wrapping_add(b)
            .wrapping_add(1)
            .checked_div(3)
            .unwrap_or(0)
    };
    let mut refs = [rgba(r0, g0, b0), rgba(r1, g1, b1), [0; 4], [0; 4]];
    if c0 > c1 || only_opaque {
        refs[2] = rgba(third(r0, r1), third(g0, g1), third(b0, b1));
        refs[3] = rgba(third(r1, r0), third(g1, g0), third(b1, b0));
    } else {
        // Rounded down, as Microsoft's d3dx9_27 (0x84 and 0xff give 0xc1, DXT1 and DXT2-5
        // alike; bcdec and Wine add 1 first: 0xc2; tools/wineprobe/d3dx9_dxt2.ms-d3dx9_27.txt).
        let half = |a: u32, b: u32| a.wrapping_add(b) >> 1;
        refs[2] = rgba(half(r0, r1), half(g0, g1), half(b0, b1));
    }
    let mut indices = word(4) | (word(5) << 8) | (word(6) << 16) | (word(7) << 24);
    for px in out.iter_mut() {
        *px = at(&refs, (indices & 3) as usize);
        indices >>= 2;
    }
}

/// bcdec__sharp_alpha_block: 4-bit alphas times 17.
fn sharp_alpha_block(block: &[u8], out: &mut Block) {
    for (i, px) in out.iter_mut().enumerate() {
        let byte = block.get(i >> 1).copied().unwrap_or(0);
        let nibble = if i & 1 == 0 { byte & 0xf } else { byte >> 4 };
        px[3] = nibble.wrapping_mul(17);
    }
}

/// bcdec__smooth_alpha_block: two endpoints, 6 interpolated values (or 4, 0 and 255), rounded
/// to nearest as Microsoft's d3dx9_27 does (bcdec and Wine add 1 before dividing: an interpolant
/// of 16 and 50 at 2/5 is 29 there, 30 in Microsoft's; tools/wineprobe/d3dx9_dxt2.ms-d3dx9_27.txt;
/// issue 1162).
fn smooth_alpha_block(block: &[u8], out: &mut Block) {
    let mut bits: u64 = 0;
    for (i, b) in block.iter().take(8).enumerate() {
        bits |= u64::from(*b) << (i.wrapping_mul(8) & 63);
    }
    let a0 = u32::from(block.first().copied().unwrap_or(0));
    let a1 = u32::from(block.get(1).copied().unwrap_or(0));
    let lerp = |w0: u32, w1: u32, d: u32| {
        (w0.wrapping_mul(a0)
            .wrapping_add(w1.wrapping_mul(a1))
            .wrapping_add(d >> 1))
        .checked_div(d)
        .unwrap_or(0) as u8
    };
    let alpha: [u8; 8] = if a0 > a1 {
        [
            a0 as u8,
            a1 as u8,
            lerp(6, 1, 7),
            lerp(5, 2, 7),
            lerp(4, 3, 7),
            lerp(3, 4, 7),
            lerp(2, 5, 7),
            lerp(1, 6, 7),
        ]
    } else {
        [
            a0 as u8,
            a1 as u8,
            lerp(4, 1, 5),
            lerp(3, 2, 5),
            lerp(2, 3, 5),
            lerp(1, 4, 5),
            0x00,
            0xff,
        ]
    };
    let mut indices = bits >> 16;
    for px in out.iter_mut() {
        px[3] = at(&alpha, (indices & 7) as usize);
        indices >>= 3;
    }
}
// provenance-end

// provenance: other-MIT bcdec.h bcdec_bc1/bc2/bc3; dispatch as in Wine dlls/d3dx9_36/d3dx_helpers.c d3dx_pixels_decompress (lines 2795-2816) (MIT)
/// bcdec_bc1 / bc2 / bc3 by D3DX format (1, 3 or 5; DXT2 and DXT4 decode as 3 and 5; their
/// colours stay premultiplied here: pixel::load divides them).
pub(super) fn decode(kind: u32, block: &[u8]) -> Block {
    let mut out = [[0u8; 4]; 16];
    match kind {
        1 => color_block(block, false, &mut out),
        // DXT2 is DXT3's layout with premultiplied colour: the explicit 4-bit alpha too (it
        // went to the DXT5 decoder; issue 980). Wine: d3dx_pixels_decompress, bcdec_bc2.
        // The colour half as DXT1's, three colours and black when c0 <= c1: Microsoft's
        // d3dx9_27 decodes DXT2-5 so (tools/wineprobe/d3dx9_dxt2.ms-d3dx9_27.txt: index 2 of
        // c0 = 0x8410 < c1 = 0xf800 is their average, index 3 black; issue 1158). bcdec (and
        // Wine) always use four colours there, as BC2/BC3 define; Microsoft's behaviour wins.
        2 | 3 => {
            color_block(block.get(8..).unwrap_or(&[]), false, &mut out);
            sharp_alpha_block(block, &mut out);
        }
        _ => {
            color_block(block.get(8..).unwrap_or(&[]), false, &mut out);
            smooth_alpha_block(block, &mut out);
        }
    }
    out
}

/// A DXT2 (`kind` 2) or DXT4 (4) block decoded with its colours divided by alpha, as
/// Microsoft's d3dx9_27 does when it loads one into a format without premultiplied alpha
/// (tools/wineprobe/d3dx9_dxt2.ms-d3dx9_27.txt, DXT2/DXT4/DXT4b; issue 980). Its division
/// works on the unquantized values: the 565 colours as c * 255 / 31 (or 63), the three-colour
/// midpoint their exact average, DXT4's interpolated alphas before rounding, and the quotient
/// c * 255 / a rounded to nearest, at most 255 (black where a is 0). The alpha bytes are
/// `decode`'s. One recorded pixel differs: DXT4b's pixel 4, red under the eighth alpha (61.7),
/// is white in Microsoft's (its zero channels become 255); here it stays red.
pub(super) fn decode_unpremultiplied(kind: u32, block: &[u8]) -> Block {
    let mut out = decode(kind, block);
    let byte = |i: usize| u32::from(block.get(i).copied().unwrap_or(0));
    let word = |i: usize| byte(i) | (byte(i.wrapping_add(1)) << 8);
    let expand = |c: u32| -> [f32; 3] {
        [
            ((c >> 11) & 0x1f) as f32 * 255.0 / 31.0,
            ((c >> 5) & 0x3f) as f32 * 255.0 / 63.0,
            (c & 0x1f) as f32 * 255.0 / 31.0,
        ]
    };
    let (c0, c1) = (word(8), word(10));
    let (e0, e1) = (expand(c0), expand(c1));
    let mix = |w0: f32, w1: f32, d: f32| -> [f32; 3] {
        [
            (e0[0] * w0 + e1[0] * w1) / d,
            (e0[1] * w0 + e1[1] * w1) / d,
            (e0[2] * w0 + e1[2] * w1) / d,
        ]
    };
    let colours = if c0 > c1 {
        [e0, e1, mix(2.0, 1.0, 3.0), mix(1.0, 2.0, 3.0)]
    } else {
        [e0, e1, mix(1.0, 1.0, 2.0), [0.0; 3]]
    };
    let alphas: [f32; 16] = if kind == 2 {
        std::array::from_fn(|i| {
            let b = byte(i >> 1);
            (if i & 1 == 0 { b & 0xf } else { b >> 4 }) as f32 * 17.0
        })
    } else {
        let (a0, a1) = (byte(0) as f32, byte(1) as f32);
        let mut bits: u64 = 0;
        for i in 0..6usize {
            bits |= u64::from(byte(i.wrapping_add(2))) << (i.wrapping_mul(8) & 63);
        }
        std::array::from_fn(|i| {
            let k = ((bits >> (i.wrapping_mul(3) & 63)) & 7) as u32;
            match (k, a0 > a1) {
                (0, _) => a0,
                (1, _) => a1,
                (k, true) => {
                    (8u32.wrapping_sub(k) as f32 * a0 + k.wrapping_sub(1) as f32 * a1) / 7.0
                }
                (6, false) => 0.0,
                (7, false) => 255.0,
                (k, false) => {
                    (6u32.wrapping_sub(k) as f32 * a0 + k.wrapping_sub(1) as f32 * a1) / 5.0
                }
            }
        })
    };
    let indices = word(12) | (word(14) << 16);
    for (i, px) in out.iter_mut().enumerate() {
        let c = at(
            &colours,
            ((indices >> (i.wrapping_mul(2) & 31)) & 3) as usize,
        );
        let a = at(&alphas, i);
        for (k, v) in px.iter_mut().take(3).enumerate() {
            *v = if a <= 0.0 {
                0
            } else {
                (at(&c, k) * 255.0 / a + 0.5).floor().min(255.0) as u8
            };
        }
    }
    out
}

// ---- encoding (stb_dxt) ----

// provenance-begin: other-MIT stb_dxt.h v1.12 stb__Mul8Bit, stb__From16Bit, stb__As16Bit, stb__Lerp13, stb__EvalColors, stb__MatchColorsBlock, stb__OptimizeColorsBlock, stb__QuantizeToInt/midpoints, stb__RefineBlock, stb__CompressColorBlock (MIT) (borderline: see plans/PROVENANCE_INVENTORY.md)
fn mul8bit(a: i32, b: i32) -> i32 {
    let t = a.wrapping_mul(b).wrapping_add(128);
    t.wrapping_add(t >> 8) >> 8
}

fn from16bit(v: u16) -> [i32; 3] {
    let v = i32::from(v);
    let rv = (v & 0xf800) >> 11;
    let gv = (v & 0x07e0) >> 5;
    let bv = v & 0x001f;
    [
        rv.wrapping_mul(33) >> 2,
        gv.wrapping_mul(65) >> 4,
        bv.wrapping_mul(33) >> 2,
    ]
}

fn as16bit(r: i32, g: i32, b: i32) -> u16 {
    ((mul8bit(r, 31) << 11)
        .wrapping_add(mul8bit(g, 63) << 5)
        .wrapping_add(mul8bit(b, 31))) as u16
}

/// stb__Lerp13 without the rounding bias: (2a + b) / 3.
fn lerp13(a: i32, b: i32) -> i32 {
    a.wrapping_mul(2)
        .wrapping_add(b)
        .checked_div(3)
        .unwrap_or(0)
}

/// stb__EvalColors: the 4 palette colours (RGB) of a 565 pair.
fn eval_colors(c0: u16, c1: u16) -> [[i32; 3]; 4] {
    let a = from16bit(c0);
    let b = from16bit(c1);
    let l = |p: [i32; 3], q: [i32; 3]| {
        [
            lerp13(p[0], q[0]) & 0xff,
            lerp13(p[1], q[1]) & 0xff,
            lerp13(p[2], q[2]) & 0xff,
        ]
    };
    [a, b, l(a, b), l(b, a)]
}

fn px(block: &Block, i: usize) -> [i32; 3] {
    let p = at(block, i);
    [i32::from(p[0]), i32::from(p[1]), i32::from(p[2])]
}

fn dot(p: [i32; 3], d: [i32; 3]) -> i32 {
    p[0].wrapping_mul(d[0])
        .wrapping_add(p[1].wrapping_mul(d[1]))
        .wrapping_add(p[2].wrapping_mul(d[2]))
}

/// stb__MatchColorsBlock: each pixel's index along the colour axis.
fn match_colors_block(block: &Block, color: &[[i32; 3]; 4]) -> u32 {
    let c = |i: usize| at(color, i);
    let dir = [
        c(0)[0].wrapping_sub(c(1)[0]),
        c(0)[1].wrapping_sub(c(1)[1]),
        c(0)[2].wrapping_sub(c(1)[2]),
    ];
    let stops: [i32; 4] = std::array::from_fn(|i| dot(c(i), dir));
    let c0_point = stops[1].wrapping_add(stops[3]);
    let half_point = stops[3].wrapping_add(stops[2]);
    let c3_point = stops[2].wrapping_add(stops[0]);
    let mut mask: u32 = 0;
    for i in (0..16).rev() {
        let d = dot(px(block, i), dir).wrapping_mul(2);
        mask <<= 2;
        mask |= if d < half_point {
            if d < c0_point { 1 } else { 3 }
        } else if d < c3_point {
            2
        } else {
            0
        };
    }
    mask
}

/// stb__OptimizeColorsBlock: the endpoints along the principal axis (4 power iterations of the
/// covariance), or luminance for a flat block; (max16, min16).
fn optimize_colors_block(block: &Block) -> (u16, u16) {
    let mut mu = [0i32; 3];
    let mut min = [0i32; 3];
    let mut max = [0i32; 3];
    for ch in 0..3 {
        let c = |i: usize| i32::from(at(&at(block, i), ch));
        let (mut muv, mut minv, mut maxv) = (c(0), c(0), c(0));
        for i in 1..16 {
            let v = c(i);
            muv = muv.wrapping_add(v);
            if v < minv {
                minv = v;
            } else if v > maxv {
                maxv = v;
            }
        }
        if let (Some(m), Some(lo), Some(hi)) = (mu.get_mut(ch), min.get_mut(ch), max.get_mut(ch)) {
            *m = muv.wrapping_add(8) >> 4;
            *lo = minv;
            *hi = maxv;
        }
    }
    let mut cov = [0i32; 6];
    for i in 0..16 {
        let p = px(block, i);
        let r = p[0].wrapping_sub(mu[0]);
        let g = p[1].wrapping_sub(mu[1]);
        let b = p[2].wrapping_sub(mu[2]);
        for (c, v) in cov.iter_mut().zip([
            r.wrapping_mul(r),
            r.wrapping_mul(g),
            r.wrapping_mul(b),
            g.wrapping_mul(g),
            g.wrapping_mul(b),
            b.wrapping_mul(b),
        ]) {
            *c = c.wrapping_add(v);
        }
    }
    let covf = cov.map(|c| c as f32 / 255.0f32);
    let mut vfr = max[0].wrapping_sub(min[0]) as f32;
    let mut vfg = max[1].wrapping_sub(min[1]) as f32;
    let mut vfb = max[2].wrapping_sub(min[2]) as f32;
    for _ in 0..4 {
        let r = vfr * covf[0] + vfg * covf[1] + vfb * covf[2];
        let g = vfr * covf[1] + vfg * covf[3] + vfb * covf[4];
        let b = vfr * covf[2] + vfg * covf[4] + vfb * covf[5];
        vfr = r;
        vfg = g;
        vfb = b;
    }
    let mut magn = f64::from(vfr.abs());
    if f64::from(vfg.abs()) > magn {
        magn = f64::from(vfg.abs());
    }
    if f64::from(vfb.abs()) > magn {
        magn = f64::from(vfb.abs());
    }
    let v = if magn < 4.0 {
        [299, 587, 114]
    } else {
        let magn = 512.0 / magn;
        [
            (f64::from(vfr) * magn) as i32,
            (f64::from(vfg) * magn) as i32,
            (f64::from(vfb) * magn) as i32,
        ]
    };
    let (mut minp, mut maxp) = (0, 0);
    let mut mind = dot(px(block, 0), v);
    let mut maxd = mind;
    for i in 1..16 {
        let d = dot(px(block, i), v);
        if d < mind {
            mind = d;
            minp = i;
        }
        if d > maxd {
            maxd = d;
            maxp = i;
        }
    }
    let [r, g, b] = px(block, maxp);
    let max16 = as16bit(r, g, b);
    let [r, g, b] = px(block, minp);
    (max16, as16bit(r, g, b))
}

fn quantize(x: f32, scale: f32, midpoints: &[f32]) -> u16 {
    let x = if x < 0.0 {
        0.0
    } else if x > 1.0 {
        1.0
    } else {
        x
    };
    let q = (x * scale) as u16;
    let mid = midpoints.get(usize::from(q)).copied().unwrap_or(1.0);
    q.wrapping_add(u16::from(x > mid))
}

fn quantize5(x: f32) -> u16 {
    quantize(x, 31.0, &MIDPOINTS5)
}

fn quantize6(x: f32) -> u16 {
    quantize(x, 63.0, &MIDPOINTS6)
}

/// stb__RefineBlock: least-squares endpoints for the current indices; whether they changed.
fn refine_block(block: &Block, max16: &mut u16, min16: &mut u16, mask: u32) -> bool {
    const W1: [i32; 4] = [3, 0, 2, 1];
    const PRODS: [i32; 4] = [0x090000, 0x000900, 0x040102, 0x010402];
    let (old_min, old_max) = (*min16, *max16);
    let (new_max, new_min);
    if (mask ^ (mask << 2)) < 4 {
        let (mut r, mut g, mut b) = (8i32, 8i32, 8i32);
        for i in 0..16 {
            let p = px(block, i);
            r = r.wrapping_add(p[0]);
            g = g.wrapping_add(p[1]);
            b = b.wrapping_add(p[2]);
        }
        let (r, g, b) = (r >> 4, g >> 4, b >> 4);
        new_max =
            (omatch(&OMATCH5, r, 0) << 11) | (omatch(&OMATCH6, g, 0) << 5) | omatch(&OMATCH5, b, 0);
        new_min =
            (omatch(&OMATCH5, r, 1) << 11) | (omatch(&OMATCH6, g, 1) << 5) | omatch(&OMATCH5, b, 1);
    } else {
        let mut akku = 0i32;
        let mut at1 = [0i32; 3];
        let mut at2 = [0i32; 3];
        let mut cm = mask;
        for i in 0..16 {
            let step = (cm & 3) as usize;
            let w1 = at(&W1, step);
            akku = akku.wrapping_add(at(&PRODS, step));
            for ((a1, a2), c) in at1.iter_mut().zip(at2.iter_mut()).zip(px(block, i)) {
                *a1 = a1.wrapping_add(w1.wrapping_mul(c));
                *a2 = a2.wrapping_add(c);
            }
            cm >>= 2;
        }
        for (a2, a1) in at2.iter_mut().zip(at1) {
            *a2 = a2.wrapping_mul(3).wrapping_sub(a1);
        }
        let xx = akku >> 16;
        let yy = (akku >> 8) & 0xff;
        let xy = akku & 0xff;
        let f = 3.0f32 / 255.0f32 / xx.wrapping_mul(yy).wrapping_sub(xy.wrapping_mul(xy)) as f32;
        let hi = |c: usize| {
            at(&at1, c)
                .wrapping_mul(yy)
                .wrapping_sub(at(&at2, c).wrapping_mul(xy)) as f32
                * f
        };
        let lo = |c: usize| {
            at(&at2, c)
                .wrapping_mul(xx)
                .wrapping_sub(at(&at1, c).wrapping_mul(xy)) as f32
                * f
        };
        new_max = (quantize5(hi(0)) << 11) | (quantize6(hi(1)) << 5) | quantize5(hi(2));
        new_min = (quantize5(lo(0)) << 11) | (quantize6(lo(1)) << 5) | quantize5(lo(2));
    }
    *min16 = new_min;
    *max16 = new_max;
    old_min != new_min || old_max != new_max
}

/// stb__CompressColorBlock (mode 0: one refinement).
fn compress_color_block(block: &Block) -> [u8; 8] {
    let first = at(block, 0);
    let (mut max16, mut min16, mut mask);
    if block.iter().all(|p| *p == first) {
        let (r, g, b) = (
            i32::from(first[0]),
            i32::from(first[1]),
            i32::from(first[2]),
        );
        mask = 0xaaaa_aaaa;
        max16 =
            (omatch(&OMATCH5, r, 0) << 11) | (omatch(&OMATCH6, g, 0) << 5) | omatch(&OMATCH5, b, 0);
        min16 =
            (omatch(&OMATCH5, r, 1) << 11) | (omatch(&OMATCH6, g, 1) << 5) | omatch(&OMATCH5, b, 1);
    } else {
        (max16, min16) = optimize_colors_block(block);
        mask = if max16 != min16 {
            match_colors_block(block, &eval_colors(max16, min16))
        } else {
            0
        };
        // refinecount 1 (mode 0): one refinement; the loop's early exits change nothing.
        if refine_block(block, &mut max16, &mut min16, mask) {
            mask = if max16 != min16 {
                match_colors_block(block, &eval_colors(max16, min16))
            } else {
                0
            };
        }
    }
    if max16 < min16 {
        std::mem::swap(&mut max16, &mut min16);
        mask ^= 0x5555_5555;
    }
    let [a, b] = max16.to_le_bytes();
    let [c, d] = min16.to_le_bytes();
    let [e, f, g, h] = mask.to_le_bytes();
    [a, b, c, d, e, f, g, h]
}
// provenance-end

// provenance: wine-port dlls/d3dx9_36/stb_dxt.h [the Wine specific tweak in stb__CompressAlphaBlock] (LGPL-2.1-or-later)
/// stb__CompressAlphaBlock with Wine's tweak (equal endpoints: all indices 0).
pub(super) fn compress_alpha_block(src: [u8; 16]) -> [u8; 8] {
    let v = |i: usize| i32::from(at(&src, i));
    let (mut mn, mut mx) = (v(0), v(0));
    for i in 1..16 {
        if v(i) < mn {
            mn = v(i);
        } else if v(i) > mx {
            mx = v(i);
        }
    }
    let mut out = [0u8; 8];
    out[0] = mx as u8;
    out[1] = mn as u8;
    // provenance: wine-port dlls/d3dx9_36/stb_dxt.h stb__CompressAlphaBlock 'Wine specific tweak' (lines 566-575) (LGPL-2.1-or-later)
    if mx == mn {
        return out;
    }
    // provenance-begin: other-MIT stb_dxt.h stb__CompressAlphaBlock (Wine copy lines 547-603) (MIT)
    let dist = mx.wrapping_sub(mn);
    let dist4 = dist.wrapping_mul(4);
    let dist2 = dist.wrapping_mul(2);
    let mut bias = if dist < 8 {
        dist.wrapping_sub(1)
    } else {
        (dist >> 1).wrapping_add(2)
    };
    bias = bias.wrapping_sub(mn.wrapping_mul(7));
    let (mut bits, mut mask, mut o) = (0u32, 0i32, 2usize);
    for i in 0..16 {
        let mut a = v(i).wrapping_mul(7).wrapping_add(bias);
        let t = if a >= dist4 { -1 } else { 0 };
        let mut ind = t & 4;
        a = a.wrapping_sub(dist4 & t);
        let t = if a >= dist2 { -1 } else { 0 };
        ind = ind.wrapping_add(t & 2);
        a = a.wrapping_sub(dist2 & t);
        ind = ind.wrapping_add(i32::from(a >= dist));
        ind = ind.wrapping_neg() & 7;
        ind ^= i32::from(2 > ind);
        mask |= ind << (bits & 31);
        bits = bits.wrapping_add(3);
        if bits >= 8 {
            if let Some(b) = out.get_mut(o) {
                *b = mask as u8;
            }
            o = o.wrapping_add(1);
            mask >>= 8;
            bits = bits.wrapping_sub(8);
        }
    }
    out
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c d3dx_compress_block (lines 3011-3058) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_compress_block for DXT1-5 (`kind` 1-5): DXT1 stb without alpha;
/// DXT2/3 the 4-bit alphas by hand (each byte's high nibbles), then stb without alpha on the
/// block with its alphas set to 255; DXT4/5 stb with alpha.
pub(super) fn encode(kind: u32, block: &Block) -> Vec<u8> {
    match kind {
        1 => compress_color_block(block).to_vec(),
        2 | 3 => {
            let mut out = Vec::with_capacity(16);
            let mut b = *block;
            for row in b.chunks_exact_mut(4) {
                let a = |i: usize| row.get(i).map_or(0, |p| p[3]);
                out.push((a(1) & 0xf0) | (a(0) >> 4));
                out.push((a(3) & 0xf0) | (a(2) >> 4));
                for p in row.iter_mut() {
                    p[3] = 0xff;
                }
            }
            out.extend_from_slice(&compress_color_block(&b));
            out
        }
    // provenance-end
        _ => {
            let mut out = compress_alpha_block(block.map(|p| p[3])).to_vec();
            let opaque = block.map(|p| [p[0], p[1], p[2], 255]);
            out.extend_from_slice(&compress_color_block(&opaque));
            out
        }
    }
}
