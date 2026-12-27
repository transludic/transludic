//! Surface::to_rgba's per-format conversion (rgba.rs, issue 2198) against bytes worked out from
//! the pixel formats themselves, never from our own conversion: hand-derived pixels per format
//! (the edges 0x0000 and 0xffff, each channel at full scale, mid-grey, and the values where the
//! expansion rules part), every 16-bit RGB565 and X1R5G5B5 value through literal 5 and 6-bit
//! tables, 24 and 32-bit byte order with the alpha byte ignored, 8-bit palette lookups, and
//! surfaces read through Surface::rgba_into at a pitch equal to the row's bytes, past it, and set
//! by SetSurfaceDesc.
//!
//! The expansion rule: a channel narrower than 8 bits has its high bits replicated into the low
//! ones (5 bits: x << 3 | x >> 2, 6 bits: x << 2 | x >> 4, 4 bits: x * 0x11), so 0 stays 0 and
//! full scale is 0xff; a channel of 8 bits or more keeps its top 8. That is GDI's rule as Wine's
//! dlls/win32u/dibdrv/primitives.c converts 16-bit DIBs to 32 (convert_to_8888: X1R5G5B5's
//! `(v << 9 & 0xf80000) | (v << 4 & 0x070000)`, R5G6B5's green `<< 4 & 0x000300`, get_field for
//! other masks), and not a plain shift (x << 3 would show full-scale 5-bit red as 0xf8). wined3d's
//! CPU converter (dlls/wined3d/surface.c convert_r5g6b5_x8r8g8b8) instead rounds x * 255 / 31 (or
//! 63) from tables, which agree except at 5-bit 3, 7, 24, 28 and 6-bit 11..=15, 48..=52, one apart:
//! `rule_differs_from_wined3d_rounding` pins where, so a switch of rule is a deliberate one.
//!
//! `old_to_rgba`, the conversion rgba.rs replaced, stays only as a differential check for masks
//! with no reference here (non-contiguous, overlapping, missing or past the pixel).

use super::rgba::{Format, convert_rows, give_scratch, take_scratch};

/// The pre-issue-2198 conversion of Surface::to_rgba's 2..=4-byte arm, verbatim but for taking
/// the packed pixels, bytes per pixel and masks as arguments. A differential check only.
fn old_to_rgba(pixels: &[u8], bpp: usize, r: u32, g: u32, b: u32) -> Vec<u8> {
    let chan = |mask: u32, v: u32| -> u8 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let bits = (mask >> shift).count_ones();
        let x = (v & mask) >> shift;
        if bits >= 8 {
            (x >> bits.saturating_sub(8)) as u8
        } else {
            // Replicate the high bits into the low ones so full scale stays full.
            let mut out = x << 8u32.saturating_sub(bits);
            let mut have = bits;
            while have < 8 {
                out |= out >> have;
                have = have.saturating_mul(2);
            }
            out as u8
        }
    };
    let values: Vec<u32> = match bpp {
        2 => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[a, b]| u32::from_le_bytes([a, b, 0, 0]))
            .collect(),
        3 => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&[a, b, c]| u32::from_le_bytes([a, b, c, 0]))
            .collect(),
        _ => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&p| u32::from_le_bytes(p))
            .collect(),
    };
    let mut buf = Vec::with_capacity(values.len().saturating_mul(4));
    for v in values {
        buf.push(chan(r, v));
        buf.push(chan(g, v));
        buf.push(chan(b, v));
        buf.push(0xff);
    }
    buf
}

/// xorshift64: the same pseudo-random pixels every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

/// The new conversion of packed pixels (one row), with `out` starting dirty so a byte left
/// unwritten shows.
fn new_to_rgba(pixels: &[u8], bpp: usize, r: u32, g: u32, b: u32) -> Vec<u8> {
    let format = Format::new(bpp, r, g, b).expect("format");
    let mut out = vec![0xa5; 7];
    assert!(convert_rows(
        &format,
        std::iter::once(Some(pixels)),
        &mut out
    ));
    out
}

fn all_16bit() -> Vec<u8> {
    (0..=u16::MAX).flat_map(u16::to_le_bytes).collect()
}

/// A 5-bit channel value x as 8 bits, by bit replication (x << 3 | x >> 2), written out.
const REP5: [u8; 32] = [
    0x00, 0x08, 0x10, 0x18, 0x21, 0x29, 0x31, 0x39, //
    0x42, 0x4a, 0x52, 0x5a, 0x63, 0x6b, 0x73, 0x7b, //
    0x84, 0x8c, 0x94, 0x9c, 0xa5, 0xad, 0xb5, 0xbd, //
    0xc6, 0xce, 0xd6, 0xde, 0xe7, 0xef, 0xf7, 0xff,
];

/// A 6-bit channel value x as 8 bits, by bit replication (x << 2 | x >> 4), written out.
const REP6: [u8; 64] = [
    0x00, 0x04, 0x08, 0x0c, 0x10, 0x14, 0x18, 0x1c, //
    0x20, 0x24, 0x28, 0x2c, 0x30, 0x34, 0x38, 0x3c, //
    0x41, 0x45, 0x49, 0x4d, 0x51, 0x55, 0x59, 0x5d, //
    0x61, 0x65, 0x69, 0x6d, 0x71, 0x75, 0x79, 0x7d, //
    0x82, 0x86, 0x8a, 0x8e, 0x92, 0x96, 0x9a, 0x9e, //
    0xa2, 0xa6, 0xaa, 0xae, 0xb2, 0xb6, 0xba, 0xbe, //
    0xc3, 0xc7, 0xcb, 0xcf, 0xd3, 0xd7, 0xdb, 0xdf, //
    0xe3, 0xe7, 0xeb, 0xef, 0xf3, 0xf7, 0xfb, 0xff,
];

/// The formats with a reference conversion here, each written from its layout (DDPIXELFORMAT's
/// masks over the little-endian pixel), not from the masks.
#[derive(Clone, Copy, Debug)]
enum Ref {
    /// R5G6B5: red bits 11..16, green 5..11, blue 0..5.
    Rgb565,
    /// X1R5G5B5: red bits 10..15, green 5..10, blue 0..5, bit 15 unused.
    Rgb555,
    /// X4R4G4B4: red bits 8..12, green 4..8, blue 0..4, the top nibble unused.
    Xrgb4444,
    /// R8G8B8: bytes B, G, R.
    Rgb888,
    /// B8G8R8: bytes R, G, B.
    Bgr888,
    /// X8R8G8B8 / A8R8G8B8: bytes B, G, R, X (or A, which a frame doesn't show).
    Xrgb8888,
    /// X2R10G10B10: red bits 20..30, green 10..20, blue 0..10; each shows its top 8.
    Xrgb2101010,
}

impl Ref {
    fn bpp(self) -> usize {
        match self {
            Ref::Rgb565 | Ref::Rgb555 | Ref::Xrgb4444 => 2,
            Ref::Rgb888 | Ref::Bgr888 => 3,
            Ref::Xrgb8888 | Ref::Xrgb2101010 => 4,
        }
    }

    fn masks(self) -> (u32, u32, u32) {
        match self {
            Ref::Rgb565 => (0xf800, 0x07e0, 0x001f),
            Ref::Rgb555 => (0x7c00, 0x03e0, 0x001f),
            Ref::Xrgb4444 => (0x0f00, 0x00f0, 0x000f),
            Ref::Rgb888 | Ref::Xrgb8888 => (0xff_0000, 0xff00, 0xff),
            Ref::Bgr888 => (0xff, 0xff00, 0xff_0000),
            Ref::Xrgb2101010 => (0x3ff0_0000, 0x000f_fc00, 0x0000_03ff),
        }
    }

    /// The pixels' R, G, B, 0xff; a partial pixel at the end is dropped.
    fn rgba(self, px: &[u8]) -> Vec<u8> {
        let p16 = px
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&p| u16::from_le_bytes(p) as usize);
        let p24 = px.as_chunks::<3>().0.iter();
        let p32 = px.as_chunks::<4>().0.iter();
        let out: Vec<[u8; 4]> = match self {
            Ref::Rgb565 => p16
                .map(|v| {
                    [
                        REP5[(v >> 11) & 31],
                        REP6[(v >> 5) & 63],
                        REP5[v & 31],
                        0xff,
                    ]
                })
                .collect(),
            Ref::Rgb555 => p16
                .map(|v| {
                    [
                        REP5[(v >> 10) & 31],
                        REP5[(v >> 5) & 31],
                        REP5[v & 31],
                        0xff,
                    ]
                })
                .collect(),
            Ref::Xrgb4444 => p16
                .map(|v| {
                    let n = |s: usize| ((v >> s) & 15) as u8 * 0x11;
                    [n(8), n(4), n(0), 0xff]
                })
                .collect(),
            Ref::Rgb888 => p24.map(|&[b, g, r]| [r, g, b, 0xff]).collect(),
            Ref::Bgr888 => p24.map(|&[r, g, b]| [r, g, b, 0xff]).collect(),
            Ref::Xrgb8888 => p32.map(|&[b, g, r, _]| [r, g, b, 0xff]).collect(),
            Ref::Xrgb2101010 => p32
                .map(|&p| {
                    let v = u32::from_le_bytes(p);
                    [(v >> 22) as u8, (v >> 12) as u8, (v >> 2) as u8, 0xff]
                })
                .collect(),
        };
        out.into_iter().flatten().collect()
    }
}

/// Hand-derived pixels of one format: (pixel bytes, R, G, B shown).
fn check_known(f: Ref, known: &[(&[u8], [u8; 3])]) {
    let (r, g, b) = f.masks();
    let px: Vec<u8> = known.iter().flat_map(|(p, _)| p.iter().copied()).collect();
    let want: Vec<u8> = known
        .iter()
        .flat_map(|&(_, [r, g, b])| [r, g, b, 0xff])
        .collect();
    assert_eq!(new_to_rgba(&px, f.bpp(), r, g, b), want, "{f:?}");
    // The reference agrees with the hand-derived bytes too.
    assert_eq!(f.rgba(&px), want, "{f:?} reference");
}

/// R5G6B5, worked out by hand (5 bits x -> x << 3 | x >> 2, 6 bits x -> x << 2 | x >> 4).
#[test]
fn rgb565_known_pixels() {
    check_known(
        Ref::Rgb565,
        &[
            (&0x0000u16.to_le_bytes(), [0x00, 0x00, 0x00]),
            (&0xffffu16.to_le_bytes(), [0xff, 0xff, 0xff]),
            (&0xf800u16.to_le_bytes(), [0xff, 0x00, 0x00]),
            (&0x07e0u16.to_le_bytes(), [0x00, 0xff, 0x00]),
            (&0x001fu16.to_le_bytes(), [0x00, 0x00, 0xff]),
            // r 0b10000 -> 0b10000_100, g 0b100000 -> 0b100000_10, b as r.
            (&0x8410u16.to_le_bytes(), [0x84, 0x82, 0x84]),
            // The least step of each: r 1 -> 0x08, g 1 -> 0x04, b 1 -> 0x08.
            (&0x0821u16.to_le_bytes(), [0x08, 0x04, 0x08]),
            // Where wined3d's rounding tables differ: r 3 -> 0x18 (0x19 there), g 11 -> 0x2c
            // (0x2d), b 7 -> 0x39 (0x3a), r 28 -> 0xe7 (0xe6), g 48 -> 0xc3 (0xc2).
            (&(3u16 << 11).to_le_bytes(), [0x18, 0x00, 0x00]),
            (&(11u16 << 5).to_le_bytes(), [0x00, 0x2c, 0x00]),
            (&7u16.to_le_bytes(), [0x00, 0x00, 0x39]),
            (&(28u16 << 11).to_le_bytes(), [0xe7, 0x00, 0x00]),
            (&(48u16 << 5).to_le_bytes(), [0x00, 0xc3, 0x00]),
        ],
    );
}

/// X1R5G5B5 by hand; bit 15 is no channel's.
#[test]
fn rgb555_known_pixels() {
    check_known(
        Ref::Rgb555,
        &[
            (&0x0000u16.to_le_bytes(), [0x00, 0x00, 0x00]),
            (&0xffffu16.to_le_bytes(), [0xff, 0xff, 0xff]),
            (&0x7fffu16.to_le_bytes(), [0xff, 0xff, 0xff]),
            (&0x8000u16.to_le_bytes(), [0x00, 0x00, 0x00]),
            (&0x7c00u16.to_le_bytes(), [0xff, 0x00, 0x00]),
            (&0x03e0u16.to_le_bytes(), [0x00, 0xff, 0x00]),
            (&0x001fu16.to_le_bytes(), [0x00, 0x00, 0xff]),
            // 16 in each channel: 0b10000 -> 0x84.
            (&0x4210u16.to_le_bytes(), [0x84, 0x84, 0x84]),
            // 3 in each: 0x18 (wined3d-style rounding would give 0x19).
            (&0x0c63u16.to_le_bytes(), [0x18, 0x18, 0x18]),
        ],
    );
}

/// Masks without a loop of their own, by hand: X4R4G4B4 (4 bits x -> x * 0x11, the top nibble
/// unused) and BGR565 (red in the low bits).
#[test]
fn general_path_known_pixels() {
    check_known(
        Ref::Xrgb4444,
        &[
            (&0x0000u16.to_le_bytes(), [0x00, 0x00, 0x00]),
            (&0xffffu16.to_le_bytes(), [0xff, 0xff, 0xff]),
            (&0xf000u16.to_le_bytes(), [0x00, 0x00, 0x00]),
            (&0x0f00u16.to_le_bytes(), [0xff, 0x00, 0x00]),
            (&0x0800u16.to_le_bytes(), [0x88, 0x00, 0x00]),
            (&0x0123u16.to_le_bytes(), [0x11, 0x22, 0x33]),
        ],
    );
    let px: Vec<u8> = [0x001fu16, 0xf800, 0x0010, 0x0000, 0xffff]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(
        new_to_rgba(&px, 2, 0x001f, 0x07e0, 0xf800),
        [
            0xff, 0x00, 0x00, 0xff, //
            0x00, 0x00, 0xff, 0xff, //
            0x84, 0x00, 0x00, 0xff, //
            0x00, 0x00, 0x00, 0xff, //
            0xff, 0xff, 0xff, 0xff,
        ]
    );
}

/// 24 and 32-bit byte order by hand (a little-endian 0x00RRGGBB is the bytes B, G, R), the X or
/// A byte never shown (the frame is opaque), and 10-bit channels keeping their top 8.
#[test]
fn wide_known_pixels() {
    check_known(
        Ref::Rgb888,
        &[
            (&[0x11, 0x22, 0x33], [0x33, 0x22, 0x11]),
            (&[0x00, 0x00, 0x00], [0x00, 0x00, 0x00]),
            (&[0xff, 0xff, 0xff], [0xff, 0xff, 0xff]),
            (&[0xff, 0x00, 0x00], [0x00, 0x00, 0xff]),
            (&[0x00, 0x00, 0xff], [0xff, 0x00, 0x00]),
        ],
    );
    check_known(
        Ref::Bgr888,
        &[
            (&[0x11, 0x22, 0x33], [0x11, 0x22, 0x33]),
            (&[0xff, 0x00, 0x00], [0xff, 0x00, 0x00]),
        ],
    );
    check_known(
        Ref::Xrgb8888,
        &[
            (&[0x11, 0x22, 0x33, 0x44], [0x33, 0x22, 0x11]),
            (&[0x11, 0x22, 0x33, 0x00], [0x33, 0x22, 0x11]),
            (&[0x11, 0x22, 0x33, 0xff], [0x33, 0x22, 0x11]),
            (&[0x00, 0x00, 0x00, 0x00], [0x00, 0x00, 0x00]),
            (&[0x00, 0x00, 0x00, 0xff], [0x00, 0x00, 0x00]),
            (&[0xff, 0xff, 0xff, 0xff], [0xff, 0xff, 0xff]),
            (&[0xff, 0xff, 0xff, 0x00], [0xff, 0xff, 0xff]),
        ],
    );
    check_known(
        Ref::Xrgb2101010,
        &[
            (&0x3fff_ffffu32.to_le_bytes(), [0xff, 0xff, 0xff]),
            (&0xc000_0000u32.to_le_bytes(), [0x00, 0x00, 0x00]),
            // 0x200 in each channel: its top 8 bits are 0x80.
            (&0x2008_0200u32.to_le_bytes(), [0x80, 0x80, 0x80]),
            // Blue 0x3fc -> 0xff; blue 0x003 (the 2 bits dropped) -> 0.
            (&0x0000_03fcu32.to_le_bytes(), [0x00, 0x00, 0xff]),
            (&0x0000_0003u32.to_le_bytes(), [0x00, 0x00, 0x00]),
        ],
    );
}

/// wined3d's convert_5to8 / convert_6to8 (dlls/wined3d/surface.c convert_r5g6b5_x8r8g8b8: round
/// x * 255 / 31 and / 63) against the bit replication used here: one apart at exactly these
/// values, the same elsewhere. A change of rule shows here and in the known pixels above.
#[test]
fn rule_differs_from_wined3d_rounding() {
    #[rustfmt::skip]
    const WINED3D_5TO8: [u8; 32] = [
        0x00, 0x08, 0x10, 0x19, 0x21, 0x29, 0x31, 0x3a, 0x42, 0x4a, 0x52, 0x5a, 0x63, 0x6b, 0x73, 0x7b,
        0x84, 0x8c, 0x94, 0x9c, 0xa5, 0xad, 0xb5, 0xbd, 0xc5, 0xce, 0xd6, 0xde, 0xe6, 0xef, 0xf7, 0xff,
    ];
    #[rustfmt::skip]
    const WINED3D_6TO8: [u8; 64] = [
        0x00, 0x04, 0x08, 0x0c, 0x10, 0x14, 0x18, 0x1c, 0x20, 0x24, 0x28, 0x2d, 0x31, 0x35, 0x39, 0x3d,
        0x41, 0x45, 0x49, 0x4d, 0x51, 0x55, 0x59, 0x5d, 0x61, 0x65, 0x69, 0x6d, 0x71, 0x75, 0x79, 0x7d,
        0x82, 0x86, 0x8a, 0x8e, 0x92, 0x96, 0x9a, 0x9e, 0xa2, 0xa6, 0xaa, 0xae, 0xb2, 0xb6, 0xba, 0xbe,
        0xc2, 0xc6, 0xca, 0xce, 0xd2, 0xd7, 0xdb, 0xdf, 0xe3, 0xe7, 0xeb, 0xef, 0xf3, 0xf7, 0xfb, 0xff,
    ];
    let differ = |ours: &[u8], theirs: &[u8]| -> Vec<usize> {
        let mut at = Vec::new();
        for (i, (&a, &b)) in ours.iter().zip(theirs).enumerate() {
            if a != b {
                assert_eq!(a.abs_diff(b), 1, "{i}");
                at.push(i);
            }
        }
        at
    };
    assert_eq!(differ(&REP5, &WINED3D_5TO8), [3, 7, 24, 28]);
    assert_eq!(
        differ(&REP6, &WINED3D_6TO8),
        [11, 12, 13, 14, 15, 48, 49, 50, 51, 52]
    );
    // Both keep the ends: 0 and full scale.
    for t in [&REP5[..], &WINED3D_5TO8, &REP6, &WINED3D_6TO8] {
        assert_eq!((t.first(), t.last()), (Some(&0), Some(&0xff)));
    }
}

#[test]
fn rgb565_every_value() {
    assert_eq!(Format::new(2, 0xf800, 0x07e0, 0x001f), Some(Format::Rgb565));
    let px = all_16bit();
    assert_eq!(
        new_to_rgba(&px, 2, 0xf800, 0x07e0, 0x001f),
        Ref::Rgb565.rgba(&px)
    );
}

#[test]
fn rgb555_every_value() {
    assert_eq!(Format::new(2, 0x7c00, 0x03e0, 0x001f), Some(Format::Rgb555));
    let px = all_16bit();
    assert_eq!(
        new_to_rgba(&px, 2, 0x7c00, 0x03e0, 0x001f),
        Ref::Rgb555.rgba(&px)
    );
}

/// Every 16-bit value through the general path: X4R4G4B4 against its reference, and (as a
/// differential check only) masks with no reference here against the replaced conversion: BGR565,
/// A1R5G5B5 with alpha set, a missing channel, a non-contiguous mask, masks past 16 bits.
#[test]
fn other_16bit_masks_every_value() {
    let px = all_16bit();
    assert_eq!(
        new_to_rgba(&px, 2, 0x0f00, 0x00f0, 0x000f),
        Ref::Xrgb4444.rgba(&px)
    );
    for (r, g, b) in [
        (0x001f, 0x07e0, 0xf800),
        (0x7c00, 0x03e0, 0x001f | 0x8000),
        (0xf800, 0, 0x001f),
        (0, 0, 0),
        (0xa500, 0x00f0, 0x0003),
        (0xffff, 0x00ff, 0xff00),
        (0x1_f800, 0xff_0000, 0x001f),
        (0x8000, 0x4000, 0x0001),
    ] {
        assert_eq!(
            new_to_rgba(&px, 2, r, g, b),
            old_to_rgba(&px, 2, r, g, b),
            "masks {r:#x} {g:#x} {b:#x}"
        );
    }
}

#[test]
fn wide_formats_random_pixels() {
    let mut rng = Rng(0x2198_2198_2198_2198);
    assert_eq!(
        Format::new(3, 0xff_0000, 0xff00, 0xff),
        Some(Format::Rgb888)
    );
    assert_eq!(
        Format::new(4, 0xff_0000, 0xff00, 0xff),
        Some(Format::Xrgb8888)
    );
    for bpp in [3usize, 4] {
        // 4099 pixels plus a partial one, which is dropped.
        let px = rng.bytes(4099 * bpp + bpp - 1);
        let refs: &[Ref] = if bpp == 3 {
            &[Ref::Rgb888, Ref::Bgr888]
        } else {
            &[Ref::Xrgb8888, Ref::Xrgb2101010]
        };
        for &f in refs {
            let (r, g, b) = f.masks();
            assert_eq!(new_to_rgba(&px, bpp, r, g, b), f.rgba(&px), "{f:?}");
        }
        // Differential only: masks with no reference here.
        for (r, g, b) in [
            (0xff00_0000, 0xff_0000, 0xff00),
            (0xffff_0000, 0, 0x0000_ffff),
            (0x00f0_0000, 0x0000_f000, 0x0000_00f0),
            (0xff_0000, 0x0f00, 0x3),
            (0xf0f0_0000, 0x0000_ff00, 0x0000_00ff),
            (0, 0, 0),
            (0xffff_ffff, 0x8000_0001, 0x7e),
        ] {
            assert_eq!(
                new_to_rgba(&px, bpp, r, g, b),
                old_to_rgba(&px, bpp, r, g, b),
                "bpp {bpp} masks {r:#x} {g:#x} {b:#x}"
            );
        }
    }
}

/// Which loop a format takes: the named ones, Wide when every channel has 8 bits or more (or
/// none), General otherwise.
#[test]
fn format_selection() {
    assert_eq!(
        Format::new(3, 0xff, 0xff00, 0xff_0000),
        Some(Format::Wide {
            bpp: 3,
            mask: [0xff, 0xff00, 0xff_0000],
            shift: [0, 8, 16],
        })
    );
    assert_eq!(
        Format::new(4, 0x3ff0_0000, 0x000f_fc00, 0),
        Some(Format::Wide {
            bpp: 4,
            mask: [0x3ff0_0000, 0x000f_fc00, 0],
            shift: [22, 12, 0],
        })
    );
    for (bpp, r, g, b) in [
        (2usize, 0x0f00u32, 0x00f0u32, 0x000fu32),
        (4, 0xff_0000, 0xff00, 0x7f),
        (2, 0x001f, 0x07e0, 0xf800),
    ] {
        assert!(
            matches!(Format::new(bpp, r, g, b), Some(Format::General { .. })),
            "{bpp} {r:#x} {g:#x} {b:#x}"
        );
    }
    for (bpp, want) in [(2usize, 2usize), (3, 3), (4, 4)] {
        let f = Format::new(bpp, 0x1, 0x2, 0x4).expect("format");
        assert_eq!(f.bytes_per_pixel(), want);
    }
    assert_eq!(Format::Rgb565.bytes_per_pixel(), 2);
    assert_eq!(Format::Rgb555.bytes_per_pixel(), 2);
    assert_eq!(Format::Rgb888.bytes_per_pixel(), 3);
    assert_eq!(Format::Xrgb8888.bytes_per_pixel(), 4);
}

#[test]
fn unsupported_pixel_sizes() {
    for bpp in [0usize, 1, 5, 8] {
        assert_eq!(Format::new(bpp, 0xf800, 0x07e0, 0x001f), None, "{bpp}");
    }
}

/// The frame buffer handed back after a present comes back for the next frame, allocation and
/// all; the last one handed back is the one kept, and one far bigger than its frame (the frame
/// shrank) gives the rest of its allocation back.
#[test]
fn scratch_buffer_is_reused() {
    let _ = take_scratch();
    let frame = vec![0u8; 4096];
    let ptr = frame.as_ptr();
    give_scratch(frame);
    let back = take_scratch();
    assert_eq!(back.as_ptr(), ptr);
    assert!(back.capacity() >= 4096);
    // Taken: the next take is a fresh, empty buffer.
    assert_eq!(take_scratch().capacity(), 0);
    give_scratch(back);
    let again = take_scratch();
    assert_eq!(again.as_ptr(), ptr);
    // The last handed back is kept, whatever its size.
    give_scratch(again);
    let small = vec![0u8; 16];
    let small_ptr = small.as_ptr();
    give_scratch(small);
    let kept = take_scratch();
    assert_eq!(kept.as_ptr(), small_ptr);
    // A frame of a quarter of the buffer: the buffer shrinks to it.
    let mut big = vec![0u8; 4096];
    big.truncate(1024);
    give_scratch(big);
    let shrunk = take_scratch();
    assert_eq!(shrunk.len(), 1024);
    assert!(shrunk.capacity() < 2048, "{}", shrunk.capacity());
}

/// Rows at a pitch past their bytes (as Surface::rgba_into reads them from guest memory)
/// convert to the reference's bytes for the rows joined; a missing row is no frame.
#[test]
fn odd_pitches_and_widths() {
    let mut rng = Rng(0x0dd_0dd_0dd);
    for f in [
        Ref::Rgb565,
        Ref::Rgb555,
        Ref::Xrgb4444,
        Ref::Rgb888,
        Ref::Xrgb8888,
        Ref::Xrgb2101010,
    ] {
        let (bpp, (r, g, b)) = (f.bpp(), f.masks());
        let format = Format::new(bpp, r, g, b).expect("format");
        for width in [1usize, 2, 3, 7, 63, 64, 333] {
            let row = width * bpp;
            for pad in [0usize, 1, 2, 3, 5, 8, 13] {
                let pitch = row + pad;
                for height in [0usize, 1, 2, 5] {
                    let mem = rng.bytes(pitch * height + 3);
                    let rows = (0..height).map(|y| mem.get(y * pitch..y * pitch + row));
                    let packed: Vec<u8> = rows.clone().flatten().flatten().copied().collect();
                    // The buffer is reused across sizes, as the frame's scratch buffer is.
                    let mut out = rng.bytes(height * 17);
                    assert!(convert_rows(&format, rows, &mut out));
                    assert_eq!(
                        out,
                        f.rgba(&packed),
                        "{f:?} width {width} pitch {pitch} height {height}"
                    );
                }
            }
        }
        // A row past the end of memory: nothing to show, and the buffer is emptied.
        let mem = rng.bytes(64);
        let rows = [Some(&mem[..8]), None, Some(&mem[8..16])];
        let mut out = vec![1u8; 32];
        assert!(!convert_rows(&format, rows.into_iter(), &mut out));
        assert!(out.is_empty());
    }
}

/// The reused buffer keeps its allocation: once it has a frame's size, the next frame of that
/// size allocates nothing.
#[test]
fn reused_buffer_keeps_its_allocation() {
    let format = Format::new(2, 0xf800, 0x07e0, 0x001f).expect("format");
    let px = all_16bit();
    let mut out = Vec::new();
    assert!(convert_rows(
        &format,
        std::iter::once(Some(&px[..])),
        &mut out
    ));
    let ptr = out.as_ptr();
    assert!(convert_rows(
        &format,
        std::iter::once(Some(&px[..])),
        &mut out
    ));
    assert_eq!(out.as_ptr(), ptr);
    assert_eq!(out.len(), 65536 * 4);
}

mod surfaces {
    //! Surfaces read through Surface::to_rgba and Surface::frame (Surface::rgba_into, or
    //! packed_pixels for 8-bit): rows at a pitch equal to their bytes (rgba_into's one-slice
    //! path), past them (an aligned pitch), and a pitch the program set with SetSurfaceDesc,
    //! each against hand-derived pixels that differ from row to row.

    use super::super::ddraw::{Frame, surface_of};
    use super::super::tests_pitch::{
        DESC, OUT, SYSTEMMEMORY, clear, map, new_ddraw, rd, setup, wr,
    };
    use super::super::{DD, IDirectDraw, IDirectDrawSurface, IDirectDrawSurface3};
    use super::{Ref, Rng, give_scratch, take_scratch};
    use runtime::Context;

    const IID: u32 = 0x2000;
    const ENTRIES: u32 = 0x2400;
    /// The program's own pixel memory, past the test heap (0x9000..0x1_9000), as tests_pitch's.
    const USER: u32 = 0x1_a000;

    /// Hand-derived pixels (bytes, R, G, B shown), 7 of them so that rows of 2, 4, 5 or 8
    /// pixels each start at a different one. R5G6B5:
    const K565: &[(&[u8], [u8; 3])] = &[
        (&[0x00, 0x00], [0x00, 0x00, 0x00]),
        (&[0xff, 0xff], [0xff, 0xff, 0xff]),
        (&[0x00, 0xf8], [0xff, 0x00, 0x00]),
        (&[0xe0, 0x07], [0x00, 0xff, 0x00]),
        (&[0x1f, 0x00], [0x00, 0x00, 0xff]),
        (&[0x10, 0x84], [0x84, 0x82, 0x84]),
        (&[0x00, 0x18], [0x18, 0x00, 0x00]),
    ];
    /// R8G8B8, bytes B, G, R.
    const K888: &[(&[u8], [u8; 3])] = &[
        (&[0x11, 0x22, 0x33], [0x33, 0x22, 0x11]),
        (&[0x00, 0x00, 0x00], [0x00, 0x00, 0x00]),
        (&[0xff, 0xff, 0xff], [0xff, 0xff, 0xff]),
        (&[0xff, 0x00, 0x00], [0x00, 0x00, 0xff]),
        (&[0x00, 0xff, 0x00], [0x00, 0xff, 0x00]),
        (&[0x00, 0x00, 0xff], [0xff, 0x00, 0x00]),
        (&[0x01, 0x80, 0xfe], [0xfe, 0x80, 0x01]),
    ];
    /// A8R8G8B8, bytes B, G, R, A: the alpha is never shown.
    const K8888: &[(&[u8], [u8; 3])] = &[
        (&[0x11, 0x22, 0x33, 0x00], [0x33, 0x22, 0x11]),
        (&[0x11, 0x22, 0x33, 0xff], [0x33, 0x22, 0x11]),
        (&[0x00, 0x00, 0x00, 0x00], [0x00, 0x00, 0x00]),
        (&[0xff, 0xff, 0xff, 0xff], [0xff, 0xff, 0xff]),
        (&[0xff, 0x00, 0x00, 0x80], [0x00, 0x00, 0xff]),
        (&[0x00, 0xff, 0x00, 0x01], [0x00, 0xff, 0x00]),
        (&[0x00, 0x00, 0xff, 0x7f], [0xff, 0x00, 0x00]),
    ];

    /// A w x h offscreen system-memory surface: `bits` a pixel, DDPF flags `flags`, masks R, G,
    /// B, A.
    fn surface(
        ctx: &mut Context,
        dd: u32,
        bits: u32,
        flags: u32,
        masks: [u32; 4],
        (w, h): (u32, u32),
    ) -> u32 {
        clear(ctx, DESC, 108);
        wr(ctx, DESC, 108);
        wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS | HEIGHT | WIDTH | PIXELFORMAT
        wr(ctx, DESC + 8, h);
        wr(ctx, DESC + 12, w);
        let pf = DESC + 72;
        wr(ctx, pf, 32);
        wr(ctx, pf + 4, flags);
        wr(ctx, pf + 12, bits);
        for (at, m) in (pf + 16..).step_by(4).zip(masks) {
            wr(ctx, at, m);
        }
        wr(ctx, DESC + 104, 0x40 | SYSTEMMEMORY); // OFFSCREENPLAIN
        assert_eq!(
            IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0),
            DD::OK,
            "{bits} bits"
        );
        rd(ctx, OUT)
    }

    /// Point `s` at the program's own w x h pixels at USER, `pitch` bytes a row
    /// (IDirectDrawSurface3::SetSurfaceDesc).
    fn set_desc(ctx: &mut Context, s: u32, (w, h): (u32, u32), pitch: u32) {
        let g = crate::iids::KNOWN
            .iter()
            .find(|(n, _, _)| *n == "IID_IDirectDrawSurface3")
            .map(|(_, g, _)| *g)
            .expect("IID_IDirectDrawSurface3");
        crate::guest::write_bytes(&mut ctx.memory, IID, &g);
        assert_eq!(IDirectDrawSurface::QueryInterface(ctx, s, IID, OUT), DD::OK);
        let s3 = rd(ctx, OUT);
        clear(ctx, DESC, 108);
        wr(ctx, DESC, 108);
        wr(ctx, DESC + 4, 0x800 | 0x8 | 0x4 | 0x2); // LPSURFACE | PITCH | WIDTH | HEIGHT
        wr(ctx, DESC + 8, h);
        wr(ctx, DESC + 12, w);
        wr(ctx, DESC + 16, pitch);
        wr(ctx, DESC + 36, USER);
        assert_eq!(
            IDirectDrawSurface3::SetSurfaceDesc(ctx, s3, DESC, 0),
            DD::OK,
            "pitch {pitch}"
        );
    }

    /// Lock `s` (bpp bytes a pixel), check its pitch is the row's bytes or past them as
    /// `packed` says, and fill it: 0xa5 everywhere (the bytes past each row), then pixel (x, y)
    /// the pixel `pick(y * w + x)`. Returns the pitch.
    fn fill(
        ctx: &mut Context,
        s: u32,
        (w, h): (u32, u32),
        bpp: u32,
        packed: bool,
        pick: impl Fn(usize) -> Vec<u8>,
    ) -> u32 {
        let (p, pitch) = map(ctx, s);
        assert_eq!(
            pitch == w * bpp,
            packed,
            "pitch {pitch} for {w} x {bpp} bytes"
        );
        assert!(pitch >= w * bpp);
        let junk = vec![0xa5u8; (pitch * h) as usize];
        crate::guest::write_bytes(&mut ctx.memory, p, &junk);
        for y in 0..h {
            for x in 0..w {
                let px = pick((y * w + x) as usize);
                crate::guest::write_bytes(&mut ctx.memory, p + y * pitch + x * bpp, &px);
            }
        }
        pitch
    }

    /// 16, 24 and 32-bit surfaces whose pitch is the row's bytes (one slice for the whole
    /// surface), past it, and set by SetSurfaceDesc either way: to_rgba and frame show every
    /// row's own pixels and none of the bytes between rows.
    #[test]
    fn rows_at_their_pitch() {
        crate::test_util::in_own_process(concat!(module_path!(), "::rows_at_their_pitch"), || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_ddraw(ctx);
            const M565: [u32; 4] = [0xf800, 0x07e0, 0x001f, 0];
            const M888: [u32; 4] = [0xff_0000, 0xff00, 0xff, 0];
            const M8888: [u32; 4] = [0xff_0000, 0xff00, 0xff, 0xff00_0000];
            // (bits, DDPF flags, masks, pixels, size, SetSurfaceDesc pitch, pitch == row)
            type Case = (
                u32,
                u32,
                [u32; 4],
                &'static [(&'static [u8], [u8; 3])],
                (u32, u32),
                Option<u32>,
                bool,
            );
            let cases: [Case; 8] = [
                (16, 0x40, M565, K565, (8, 4), None, true),
                (24, 0x40, M888, K888, (8, 4), None, true),
                (24, 0x40, M888, K888, (5, 3), None, false),
                (32, 0x40 | 0x1, M8888, K8888, (2, 3), None, true), // RGB | ALPHAPIXELS
                (16, 0x40, M565, K565, (4, 3), Some(8), true),
                (16, 0x40, M565, K565, (4, 3), Some(12), false),
                (24, 0x40, M888, K888, (4, 3), Some(12), true),
                (24, 0x40, M888, K888, (4, 3), Some(20), false),
            ];
            for (bits, flags, masks, known, size, desc_pitch, packed) in cases {
                let what = format!("{bits} bits {size:?} pitch {desc_pitch:?}");
                let s = surface(ctx, dd, bits, flags, masks, size);
                if let Some(pitch) = desc_pitch {
                    set_desc(ctx, s, size, pitch);
                }
                let pick = |i: usize| known.get(i % known.len()).expect("pixel");
                let pitch = fill(ctx, s, size, bits / 8, packed, |i| pick(i).0.to_vec());
                if let Some(want) = desc_pitch {
                    assert_eq!(pitch, want, "{what}");
                }
                let n = (size.0 * size.1) as usize;
                let want: Vec<u8> = (0..n)
                    .flat_map(|i| {
                        let [r, g, b] = pick(i).1;
                        [r, g, b, 0xff]
                    })
                    .collect();
                let (addr, _) = surface_of(s).expect("surface");
                let dd = super::super::lock();
                let surf = dd.surface(addr).expect("surface");
                let got = surf.to_rgba(&ctx.memory, None).expect("to_rgba");
                assert_eq!(&*got, &want[..], "{what}: to_rgba");
                let Some(Frame::Rgba(px)) = surf.frame(&ctx.memory, None) else {
                    panic!("{what}: no RGBA frame");
                };
                assert_eq!(&*px, &want[..], "{what}: frame");
                Frame::Rgba(px).recycle();
            }
        });
    }

    /// An 8-bit surface shows each index as its palette entry (PALETTEENTRY: peRed, peGreen,
    /// peBlue, peFlags), packed and at an aligned pitch; its frame is the indices, rows joined,
    /// and the palette as R, G, B, 0xff.
    #[test]
    fn palettized_rows_through_the_palette() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::palettized_rows_through_the_palette"),
            || {
                let mut ctx = setup();
                let ctx = &mut ctx;
                let dd = new_ddraw(ctx);
                let entries: [(u8, [u8; 3]); 7] = [
                    (0x00, [0x10, 0x20, 0x30]),
                    (0x01, [0xff, 0x00, 0x80]),
                    (0x7f, [0xaa, 0xbb, 0xcc]),
                    (0xff, [0x01, 0x02, 0x03]),
                    (0x02, [0x00, 0xff, 0x01]),
                    (0x80, [0x80, 0x80, 0x80]),
                    (0x10, [0x12, 0x34, 0x56]),
                ];
                clear(ctx, ENTRIES, 1024);
                for &(i, [r, g, b]) in &entries {
                    let at = ENTRIES + 4 * u32::from(i);
                    crate::guest::write_bytes(&mut ctx.memory, at, &[r, g, b, 0]);
                }
                assert_eq!(
                    IDirectDraw::CreatePalette(ctx, dd, 0x4 | 0x40, ENTRIES, OUT, 0), // 8BIT | ALLOW256
                    DD::OK
                );
                let pal = rd(ctx, OUT);
                for (size, packed) in [((8u32, 3u32), true), ((5, 3), false)] {
                    // DDPF_PALETTEINDEXED8 | DDPF_RGB.
                    let s = surface(ctx, dd, 8, 0x20 | 0x40, [0; 4], size);
                    assert_eq!(IDirectDrawSurface::SetPalette(ctx, s, pal), DD::OK);
                    let pick = |i: usize| entries.get(i % entries.len()).expect("entry");
                    fill(ctx, s, size, 1, packed, |i| vec![pick(i).0]);
                    let n = (size.0 * size.1) as usize;
                    let want: Vec<u8> = (0..n)
                        .flat_map(|i| {
                            let [r, g, b] = pick(i).1;
                            [r, g, b, 0xff]
                        })
                        .collect();
                    let (addr, _) = surface_of(s).expect("surface");
                    let dd = super::super::lock();
                    let surf = dd.surface(addr).expect("surface");
                    let pal_ref = surf.palette.and_then(|p| dd.palettes.get(&p));
                    let got = surf.to_rgba(&ctx.memory, pal_ref).expect("to_rgba");
                    assert_eq!(&*got, &want[..], "{size:?}: to_rgba");
                    let Some(Frame::Indexed(px, colors)) = surf.frame(&ctx.memory, pal_ref) else {
                        panic!("{size:?}: no indexed frame");
                    };
                    let indices: Vec<u8> = (0..n).map(|i| pick(i).0).collect();
                    assert_eq!(&*px, &indices[..], "{size:?}: frame indices");
                    for &(i, [r, g, b]) in &entries {
                        let at = 4 * usize::from(i);
                        assert_eq!(colors.get(at..at + 4), Some(&[r, g, b, 0xff][..]), "{i}");
                    }
                }
            },
        );
    }

    /// Surface::frame hands the host a 16 or 32-bit surface's pixels as to_rgba converts them,
    /// at a pitch past the row's bytes, and Frame::recycle hands the buffer back for the next
    /// frame.
    #[test]
    fn frame_is_to_rgba_in_a_reused_buffer() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::frame_is_to_rgba_in_a_reused_buffer"),
            || {
                let mut ctx = setup();
                let ctx = &mut ctx;
                let dd = new_ddraw(ctx);
                let mut rng = Rng(0xf4a3e);
                for f in [Ref::Rgb565, Ref::Rgb555, Ref::Xrgb8888] {
                    let (w, h) = (5u32, 3u32);
                    let bpp = f.bpp();
                    let (r, g, b) = f.masks();
                    let s = surface(ctx, dd, bpp as u32 * 8, 0x40, [r, g, b, 0], (w, h));
                    let (p, pitch) = map(ctx, s);
                    let (row, pitch) = (w as usize * bpp, pitch as usize);
                    // 5 pixels of 2 bytes are 10 of a 16-byte row: the frame skips the rest.
                    assert!(pitch > row, "{f:?}: pitch {pitch}");
                    let fill = rng.bytes(pitch * h as usize);
                    crate::guest::write_bytes(&mut ctx.memory, p, &fill);
                    // Each row's first `row` bytes, at a stride of pitch.
                    let packed: Vec<u8> = (0..h as usize)
                        .flat_map(|y| {
                            let at = y * pitch;
                            fill.get(at..at + row)
                                .expect("row in the fill")
                                .iter()
                                .copied()
                        })
                        .collect();
                    let want = f.rgba(&packed);
                    let (addr, _) = surface_of(s).expect("surface");
                    let dd = super::super::lock();
                    let surf = dd.surface(addr).expect("surface");
                    let got = surf.to_rgba(&ctx.memory, None).expect("to_rgba");
                    assert_eq!(&*got, &want[..], "{f:?}: to_rgba");
                    let _ = take_scratch();
                    let Some(Frame::Rgba(px)) = surf.frame(&ctx.memory, None) else {
                        panic!("{f:?}: no RGBA frame");
                    };
                    assert_eq!(&*px, &want[..], "{f:?}: frame");
                    Frame::Rgba(px).recycle();
                    let back = take_scratch();
                    assert!(back.capacity() >= want.len(), "{f:?}: not recycled");
                    give_scratch(back);
                }
            },
        );
    }
}

/// `cargo test --release -p winapi tests_to_rgba::bench -- --ignored --nocapture`: ns per
/// 640x480 frame, old conversion vs new, for RGB565 and X8R8G8B8 (issue 2198's microbenchmark).
#[test]
#[ignore]
fn bench() {
    let mut rng = Rng(0xbe_4c4);
    for (bpp, r, g, b) in [
        (2usize, 0xf800u32, 0x07e0u32, 0x001fu32),
        (2, 0x7c00, 0x03e0, 0x001f),
        (3, 0xff_0000, 0xff00, 0xff),
        (4, 0xff_0000, 0xff00, 0xff),
        (2, 0x0f00, 0x00f0, 0x000f),
    ] {
        let px = rng.bytes(640 * 480 * bpp);
        let format = Format::new(bpp, r, g, b).expect("format");
        let frames = 200u32;
        let t = std::time::Instant::now();
        let mut sink = 0u64;
        for _ in 0..frames {
            let v = old_to_rgba(std::hint::black_box(&px), bpp, r, g, b);
            sink = sink.wrapping_add(v[v.len() / 2] as u64);
        }
        let old = t.elapsed() / frames;
        let mut out = Vec::new();
        let t = std::time::Instant::now();
        for _ in 0..frames {
            convert_rows(
                &format,
                std::iter::once(Some(std::hint::black_box(&px[..]))),
                &mut out,
            );
            sink = sink.wrapping_add(out[out.len() / 2] as u64);
        }
        let new = t.elapsed() / frames;
        println!(
            "to_rgba bench bpp {bpp} masks {r:#x}/{g:#x}/{b:#x} 640x480: old {old:?}/frame, new {new:?}/frame, {:.1}x ({sink})",
            old.as_secs_f64() / new.as_secs_f64()
        );
    }
}
