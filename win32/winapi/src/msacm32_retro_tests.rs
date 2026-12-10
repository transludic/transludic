//! Retro-review bugs in the ACM stream code (deusex-web traces/retro-review/kernel-misc.md).

use super::adpcm::{WAVE_FORMAT_ADPCM, WAVE_FORMAT_PCM, Wfx, decode};

/// Issue 1119: stereo MS ADPCM with wSamplesPerBlock 1, as recorded under Wine 12 (deusex-web
/// tools/wineprobe/msacm32_spb1.wine.txt: "src used 28 dst used 8", out 03 00 04 00 01 00 02 00 twice). Wine's decoder (msadp32.c cvtSSms16K)
/// counts the block's nibbles in an int, 1 - 2 = -1, and runs none: each block gives its four
/// head samples. The u32 count here wrapped to 4 294 967 295 and ran out of memory.
#[test]
fn stereo_one_sample_blocks_end() {
    let src = Wfx {
        tag: WAVE_FORMAT_ADPCM,
        channels: 2,
        rate: 22050,
        avg: 0,
        align: 14,
        bits: 4,
        cb_size: 32,
        samples_per_block: 1,
    };
    let dst = Wfx {
        tag: WAVE_FORMAT_PCM,
        channels: 2,
        rate: 22050,
        avg: 0,
        align: 4,
        bits: 16,
        cb_size: 0,
        samples_per_block: 0,
    };
    // Two blocks: predictors 0, deltas 16, sample1 (L, R) = (1, 2), sample2 = (3, 4).
    let block: [u8; 14] = [0, 0, 16, 0, 16, 0, 1, 0, 2, 0, 3, 0, 4, 0];
    let mut data = block.to_vec();
    data.extend(block);
    let (used_src, used_dst, out) = decode(&src, &dst, &data, 64);
    // nblock = min(28 / 14, 64 / (1 * 4)) = 2; *ndst = 2 * 1 * 4 (Wine's arithmetic).
    assert_eq!((used_src, used_dst), (28, 8));
    // Each block: sample2 L, sample2 R, sample1 L, sample1 R.
    let one: Vec<u8> = [3i16, 4, 1, 2]
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .collect();
    assert_eq!(out, [one.clone(), one].concat());
}
