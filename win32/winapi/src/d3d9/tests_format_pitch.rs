//! YUY2/UYVY/R8G8_B8G8/G8R8_G8B8 2x1 block dimensions and 4-byte uncompressed pitch alignment.

use super::*;

#[test]
fn packed_yuv_blocks_and_uncompressed_pitch_alignment() {
    let yuy2 = u32::from_le_bytes(*b"YUY2");
    let uyvy = u32::from_le_bytes(*b"UYVY");
    let rgbg = u32::from_le_bytes(*b"RGBG");
    let grgb = u32::from_le_bytes(*b"GRGB");

    for fmt in [yuy2, uyvy, rgbg, grgb] {
        assert_eq!(format_block_dim(fmt), (2, 1, 4), "format {fmt:#x}");
        // 24x8 volume slice: row pitch = (24 / 2) * 4 = 48, slice pitch = 48 * 8 = 384.
        assert_eq!(image_size(fmt, 24, 8), (48, 384));
        // Odd width rounds up to whole 2-pixel block.
        assert_eq!(image_size(fmt, 5, 3), (12, 36));
    }

    // Uncompressed 16-bit R5G6B5 5x5: raw pitch = 10 -> aligned to 4 bytes = 12.
    assert_eq!(image_size(fmt::R5G6B5, 5, 5), (12, 60));
    // Uncompressed 8-bit A8 5x3: raw pitch = 5 -> aligned to 4 bytes = 8.
    assert_eq!(image_size(fmt::A8, 5, 3), (8, 24));
    // DXT1 5x3: 2x1 blocks = 16 bytes pitch, 16 bytes total (4x4 blocks).
    assert_eq!(image_size(D3DFMT_DXT1, 5, 3), (16, 16));
}
