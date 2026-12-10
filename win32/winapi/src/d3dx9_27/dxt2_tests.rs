//! DXT2-DXT5 source blocks loaded into A8R8G8B8 (issue 980): DXT2 uses DXT3's explicit 4-bit
//! alpha (it went through the DXT5 decoder) and its colours come back divided by it, against Microsoft's d3dx9_27 run natively
//! (deusex-web tools/wineprobe/d3dx9_dxt2.c, d3dx9_dxt2.ms-d3dx9_27.txt).

use super::pixel::{self, D3DX_FILTER_NONE, Id, Px};

/// The probe's block: explicit alphas 0..15 (DXT2/3) or endpoints and indices (DXT4/5), then
/// c0 = 0x8410, c1 = 0xf800 and rows of index 0, 1, 2, 3.
const BLOCK: [u8; 16] = [
    0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe, 0x10, 0x84, 0x00, 0xf8, 0x00, 0x55, 0xaa, 0xff,
];

/// The 16 pixels as A8R8G8B8 dwords.
fn load(id: Id) -> Vec<u32> {
    let src = Px {
        buf: BLOCK.to_vec(),
        off: 0,
        row_pitch: 16,
        slice_pitch: 16,
        palette: None,
        size: [4, 4, 1],
        rect: [0, 0, 4, 4],
    };
    let mut dst = Px {
        buf: vec![0; 64],
        off: 0,
        row_pitch: 16,
        slice_pitch: 64,
        palette: None,
        size: [4, 4, 1],
        rect: [0, 0, 4, 4],
    };
    let (sd, dd) = (pixel::desc(id), pixel::desc(Id::B8G8R8A8));
    pixel::load(&mut dst, &dd, &src, &sd, D3DX_FILTER_NONE, 0).unwrap();
    dst.buf
        .chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

#[rustfmt::skip]
const DXT2: [u32; 16] = [
    0x00000000, 0x11ffffff, 0x22ffffff, 0x33ffffff,
    0x44ff0000, 0x55ff0000, 0x66ff0000, 0x77ff0000,
    0x88ff797b, 0x99ff6c6e, 0xaaff6163, 0xbbff585a,
    0xcc000000, 0xdd000000, 0xee000000, 0xff000000,
];
#[rustfmt::skip]
const DXT3: [u32; 16] = [
    0x00848284, 0x11848284, 0x22848284, 0x33848284,
    0x44ff0000, 0x55ff0000, 0x66ff0000, 0x77ff0000,
    0x88c14142, 0x99c14142, 0xaac14142, 0xbbc14142,
    0xcc000000, 0xdd000000, 0xee000000, 0xff000000,
];
#[rustfmt::skip]
const DXT5: [u32; 16] = [
    0x24848284, 0x17848284, 0x32848284, 0x1e848284,
    0xffff0000, 0x10ff0000, 0x00ff0000, 0x24ff0000,
    0x17c14142, 0xffc14142, 0x17c14142, 0x00c14142,
    0x2b000000, 0x2b000000, 0xff000000, 0xff000000,
];

/// Each channel within `tol` of Microsoft's.
fn near(got: &[u32], want: &[u32], tol: i32, what: &str) {
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        for k in 0..4 {
            let (a, b) = ((g >> (8 * k)) & 0xff, (w >> (8 * k)) & 0xff);
            assert!(
                (a as i32 - b as i32).abs() <= tol,
                "{what} pixel {i}: {g:08x} vs {w:08x}"
            );
        }
    }
}

#[test]
fn dxt2_uses_explicit_alpha() {
    // Alphas exactly as Microsoft's; colours within one (bcdec's interpolation rounding). DXT2's
    // colours are divided by alpha as Microsoft does, in integers rounded down (66 * 255 / 136
    // = 123.75 -> 0x7b; Wine's float path gives 0xa5 there).
    let alphas = |v: &[u32]| v.iter().map(|p| p >> 24).collect::<Vec<_>>();
    for (id, want, what) in [
        (Id::Dxt2, DXT2, "DXT2"),
        (Id::Dxt3, DXT3, "DXT3"),
        (Id::Dxt5, DXT5, "DXT5"),
    ] {
        let got = load(id);
        assert_eq!(alphas(&got), alphas(&want), "{what}");
        near(&got, &want, 1, what);
    }
}
