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

/// The same two blocks through acmStreamConvert with cbDstLength 8: the four head samples of
/// both blocks (16 bytes) outgrow it. Wine writes all 16 (the probe's buffer was larger); the
/// output is cut at cbDstLength, a faked "differs" hit, and cbDstLengthUsed stays 8 (Wine's).
#[test]
fn stereo_one_sample_blocks_cut_at_dst_length() {
    use super::*;
    let mut ctx = crate::test_util::context_with(0x10000);
    let (srcfmt, dstfmt, phas, hdr, src, dst) = (0x2000, 0x2100, 0x2200, 0x2300, 0x3000, 0x4000);
    // WAVE_FORMAT_ADPCM stereo, nBlockAlign 14, wSamplesPerBlock 1, the 7 standard coefficients.
    let coef: [(i16, i16); 7] = [
        (256, 0),
        (512, -256),
        (0, 0),
        (192, 64),
        (240, 0),
        (460, -208),
        (392, -232),
    ];
    ctx.memory.write::<[u16; 2]>(srcfmt, [2, 2]);
    ctx.memory
        .write::<[u32; 2]>(srcfmt + 4, [22050, 22050 * 14]);
    ctx.memory.write::<[u16; 5]>(srcfmt + 12, [14, 4, 32, 1, 7]);
    for (i, (a, b)) in coef.iter().enumerate() {
        ctx.memory
            .write::<[i16; 2]>(srcfmt + 22 + 4 * i as u32, [*a, *b]);
    }
    ctx.memory.write::<[u16; 2]>(dstfmt, [1, 2]);
    ctx.memory.write::<[u32; 2]>(dstfmt + 4, [22050, 22050 * 4]);
    ctx.memory.write::<[u16; 3]>(dstfmt + 12, [4, 16, 0]);
    assert_eq!(
        acmStreamOpen(&mut ctx, phas, 0, srcfmt, dstfmt, 0, 0, 0, 0),
        0
    );
    let has = ctx.memory.read::<u32>(phas);
    let block: [u8; 14] = [0, 0, 16, 0, 16, 0, 1, 0, 2, 0, 3, 0, 4, 0];
    ctx.memory.write(src, block);
    ctx.memory.write(src + 14, block);
    ctx.memory.write::<[u8; 32]>(dst, [0xcc; 32]);
    ctx.memory.write::<[u32; 21]>(hdr, [0; 21]);
    ctx.memory.write::<u32>(hdr, 84);
    ctx.memory.write::<[u32; 2]>(hdr + 12, [src, 28]);
    ctx.memory.write::<[u32; 2]>(hdr + 28, [dst, 8]);
    assert_eq!(acmStreamPrepareHeader(&mut ctx, has, hdr, 0), 0);
    let before = crate::faked::snapshot()
        .iter()
        .filter(|f| f.1 == "msacm32" && f.2.contains("cbDstLength"))
        .map(|f| f.3)
        .sum::<u64>();
    assert_eq!(acmStreamConvert(&mut ctx, has, hdr, 0), 0);
    // "src used 28 dst used 8" (msacm32_spb1.wine.txt).
    assert_eq!(ctx.memory.read::<u32>(hdr + 20), 28);
    assert_eq!(ctx.memory.read::<u32>(hdr + 36), 8);
    let mut want = [0xccu8; 32];
    want[..8].copy_from_slice(&[3, 0, 4, 0, 1, 0, 2, 0]);
    assert_eq!(ctx.memory.read::<[u8; 32]>(dst), want);
    let after = crate::faked::snapshot()
        .iter()
        .filter(|f| f.1 == "msacm32" && f.2.contains("cbDstLength"))
        .map(|f| f.3)
        .sum::<u64>();
    assert!(after > before, "the cut is a faked hit");
}
