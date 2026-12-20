//! DXT2-DXT5 source blocks loaded into A8R8G8B8 (issue 980): DXT2 uses DXT3's explicit 4-bit
//! alpha (it went through the DXT5 decoder) and its colours come back divided by it, against Microsoft's d3dx9_27 run natively
//! (deusex-web tools/wineprobe/d3dx9_dxt2.c, d3dx9_dxt2.ms-d3dx9_27.txt).

use super::pixel::{self, D3DX_FILTER_NONE, Id, Px};

/// The probe's block: explicit alphas 0..15 (DXT2/3) or endpoints and indices (DXT4/5), then
/// c0 = 0x8410, c1 = 0xf800 and rows of index 0, 1, 2, 3.
const BLOCK: [u8; 16] = [
    0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe, 0x10, 0x84, 0x00, 0xf8, 0x00, 0x55, 0xaa, 0xff,
];

/// The probe's second block: a0 = 0xf0 > a1 = 0x20 (eight alphas), the same indices and colours.
const BLOCK2: [u8; 16] = [
    0xf0, 0x20, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe, 0x10, 0x84, 0x00, 0xf8, 0x00, 0x55, 0xaa, 0xff,
];

/// A 4x4 surface of `bytes`, row pitch `pitch`, its `rect` the loaded region.
fn px(bytes: Vec<u8>, pitch: u32, rect: [i32; 4]) -> Px {
    let len = bytes.len() as u32;
    Px {
        buf: bytes,
        off: 0,
        row_pitch: pitch,
        slice_pitch: len,
        palette: None,
        size: [4, 4, 1],
        rect,
    }
}

const ALL: [i32; 4] = [0, 0, 4, 4];

/// `block` of format `id` loaded into a 4x4 surface of format `to`: the surface's bytes.
fn load_into(id: Id, block: &[u8], to: Id, dst_bytes: Vec<u8>, dst_pitch: u32) -> Vec<u8> {
    let pitch = block.len() as u32;
    let src = px(block.to_vec(), pitch, ALL);
    let mut dst = px(dst_bytes, dst_pitch, ALL);
    let (sd, dd) = (pixel::desc(id), pixel::desc(to));
    pixel::load(&mut dst, &dd, &src, &sd, D3DX_FILTER_NONE, 0).unwrap();
    dst.buf
}

/// The 16 pixels as A8R8G8B8 dwords.
fn dwords(b: &[u8]) -> Vec<u32> {
    b.chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

/// `block` of format `id` read as A8R8G8B8.
fn load_block(id: Id, block: &[u8]) -> Vec<u32> {
    dwords(&load_into(id, block, Id::B8G8R8A8, vec![0; 64], 16))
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

#[rustfmt::skip]
const DXT4: [u32; 16] = [
    0x24ffffff, 0x17ffffff, 0x32ffffff, 0x1effffff,
    0xffff0000, 0x10ff0000, 0x00000000, 0x24ff0000,
    0x17ffffff, 0xffc14142, 0x17ffffff, 0x00000000,
    0x2b000000, 0x2b000000, 0xff000000, 0xff000000,
];
#[rustfmt::skip]
const DXT4B: [u32; 16] = [
    0x97dedbde, 0xd2a09da0, 0x20ffffff, 0xb5bab7ba,
    0x3eff0000, 0xf0ff0000, 0x5bff0000, 0x97ff0000,
    0xd2ea4f50, 0x3effffff, 0xd2ea4f50, 0x5bffb5b8,
    0x79000000, 0x79000000, 0x3e000000, 0x3e000000,
];
#[rustfmt::skip]
const DXT5B: [u32; 16] = [
    0x97848284, 0xd2848284, 0x20848284, 0xb5848284,
    0x3eff0000, 0xf0ff0000, 0x5bff0000, 0x97ff0000,
    0xd2c14142, 0x3ec14142, 0xd2c14142, 0x5bc14142,
    0x79000000, 0x79000000, 0x3e000000, 0x3e000000,
];
#[rustfmt::skip]
const DXT1: [u32; 16] = [
    0xff848284, 0xff848284, 0xff848284, 0xff848284,
    0xffff0000, 0xffff0000, 0xffff0000, 0xffff0000,
    0xffc14142, 0xffc14142, 0xffc14142, 0xffc14142,
    0x00000000, 0x00000000, 0x00000000, 0x00000000,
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
fn dxt_blocks_as_microsoft() {
    // Exactly Microsoft's: explicit (DXT2/3) and interpolated alphas, both DXT5 alpha modes
    // (a0 <= a1: six values and 0, 255; a0 > a1: eight values) rounded to nearest, the
    // three-colour mode with its midpoint rounded down (0xc1) and black, and DXT2/4 colours
    // divided by alpha on the unquantized values, rounded to nearest
    // (dxt::decode_unpremultiplied; Wine's float path on 8-bit pixels gives 0xa5 for
    // Microsoft's 0x7b).
    for (id, block, want, what) in [
        (Id::Dxt2, &BLOCK[..], DXT2, "DXT2"),
        (Id::Dxt3, &BLOCK[..], DXT3, "DXT3"),
        (Id::Dxt4, &BLOCK[..], DXT4, "DXT4"),
        (Id::Dxt5, &BLOCK[..], DXT5, "DXT5"),
        (Id::Dxt4, &BLOCK2[..], DXT4B, "DXT4b"),
        (Id::Dxt5, &BLOCK2[..], DXT5B, "DXT5b"),
        (Id::Dxt1, &BLOCK[8..], DXT1, "DXT1"),
    ] {
        let got = load_block(id, block);
        near(&got, &want, 0, what);
    }
}

#[test]
fn dxt2_into_dxt2_stays_premultiplied() {
    // Premultiplied to premultiplied: the colours aren't divided by alpha on the way; Microsoft
    // keeps the block's bytes ("DXT2toDXT2.raw" is BLOCK).
    let out = load_into(Id::Dxt2, &BLOCK, Id::Dxt2, vec![0; 16], 16);
    assert_eq!(out, BLOCK);
}

#[test]
fn partial_update_decodes_three_colours() {
    // One white pixel loaded into a DXT5 surface holding BLOCK: the old block is decoded in
    // the three-colour mode (its index-3 pixels black, re-encoded as Microsoft's dark red
    // 0x840000, not as the four-colour mode's 0xd62b2c), alphas kept.
    let src = Px {
        buf: vec![0xff; 4],
        off: 0,
        row_pitch: 4,
        slice_pitch: 4,
        palette: None,
        size: [1, 1, 1],
        rect: [0, 0, 1, 1],
    };
    let mut dst = px(BLOCK.to_vec(), 16, [0, 0, 1, 1]);
    let (sd, dd) = (pixel::desc(Id::B8G8R8A8), pixel::desc(Id::Dxt5));
    pixel::load(&mut dst, &dd, &src, &sd, D3DX_FILTER_NONE, 0).unwrap();
    let got = load_block(Id::Dxt5, &dst.buf);
    // The encoders differ (Microsoft's white is 0xcedbde and its alphas come back as they
    // were; stb_dxt's are coarser), so only what the decode decides is checked: the old
    // index-3 row comes back dark (Microsoft: 0x840000), where the four-colour mode's
    // 0xd62b2c would re-encode red.
    assert_eq!(got.first().map(|p| p >> 24), Some(0xff));
    for (i, p) in got.iter().enumerate().skip(12) {
        assert!((p >> 16) & 0xff <= 0x90, "pixel {i}: {p:08x}");
    }
}

#[test]
fn dxt2_into_dxt4_stays_premultiplied() {
    // DXT2 into DXT4 (both premultiplied; not a byte copy: decoded and re-encoded): the
    // colours aren't divided by alpha on the way. Row 0 is grey under alphas 0x00..0x33, which
    // divided would be white (DXT2's row 0: 0x11ffffff ...); kept premultiplied they stay far
    // from it whatever the encoder does with them. Ours: DXT2 -> DXT4 isn't probed.
    let out = load_into(Id::Dxt2, &BLOCK, Id::Dxt4, vec![0; 16], 16);
    let got = load_block(Id::Dxt5, &out);
    for (i, p) in got.iter().take(4).enumerate() {
        assert!(p & 0x00ff_ffff != 0x00ff_ffff, "pixel {i}: {p:08x}");
        assert!((p >> 16) & 0xff < 0xc0, "pixel {i}: {p:08x}");
    }
}
