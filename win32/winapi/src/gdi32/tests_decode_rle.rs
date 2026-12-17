//! decode_rle against the RLE formats as Microsoft documents them (Bitmap Compression, "RLE4" and
//! "RLE8": encoded runs alternate the two nibbles starting with the high one; an absolute run's
//! pixels start at its first byte's high nibble wherever the run starts, and the run is padded to
//! a word). The expected pixels are the documented decoding, not our output.

use super::bitmap::decode_rle;

fn decode(stream: &[u8], bpp: u32, width: u32) -> Vec<u8> {
    let mut out = vec![0xee; width as usize];
    let size = stream.len() as u32;
    decode_rle(
        |i| stream.get(i as usize).copied(),
        size,
        bpp,
        width,
        1,
        &mut out,
    );
    out
}

/// MS's RLE4 examples: "03 04" is 0 4 0, "05 06" is 0 6 0 6 0 (the high nibble first).
#[test]
fn rle4_encoded_nibble_order() {
    let got = decode(&[0x03, 0x04, 0x05, 0x06, 0x00, 0x01], 4, 8);
    assert_eq!(got, [0, 4, 0, 0, 6, 0, 6, 0]);
}

/// An absolute run of 5 RLE4 pixels takes 3 bytes, padded to 4; it starts at an odd x but its
/// first pixel is still its first byte's high nibble. The "02 77" after the pad is the next run.
#[test]
fn rle4_absolute_odd_count_odd_start() {
    let stream = [
        0x01, 0xf0, // one pixel F at x 0
        0x00, 0x05, 0x12, 0x34, 0x50, 0x00, // absolute: 1 2 3 4 5, one pad byte
        0x02, 0x77, // 7 7
        0x00, 0x01, // end of bitmap
    ];
    assert_eq!(decode(&stream, 4, 8), [0xf, 1, 2, 3, 4, 5, 7, 7]);
}

/// A 255-pixel RLE8 absolute run is 255 bytes padded to 256 (MS: absolute runs are word
/// aligned); the run after the pad byte draws on.
#[test]
fn rle8_absolute_255_word_padded() {
    let mut stream = vec![0x00, 0xff];
    stream.extend((0..255u32).map(|k| 0x10 + (k % 7) as u8));
    stream.push(0x00); // the pad byte
    stream.extend([0x03, 0x09, 0x00, 0x01]);
    let got = decode(&stream, 8, 260);
    let expect: Vec<u8> = (0..255u32)
        .map(|k| 0x10 + (k % 7) as u8)
        .chain([9, 9, 9, 0xee, 0xee])
        .collect();
    assert_eq!(got, expect);
}
