//! Review round 1 of issue 1380 (winmmext-fixes).

use super::*;
use crate::test_util::{context, in_own_process};

/// A block converted to a different stream size (24-bit stereo, 6 program bytes a frame, played
/// as 4 bytes of 16-bit stereo) reports its share played in program bytes: consumed * len /
/// out_len, not half of it. Wine: dlls/winmm/waveform.c WINMM_GetPosition (played frames).
#[test]
fn converted_block_position_scales_by_its_sizes() {
    let mut b = Blocks::default();
    b.push(0x100, 6000, 4000);
    // 2000 of the 4000 stream bytes played: half the block, 3000 program bytes.
    assert_eq!(b.retire(2000), (vec![], 3000));
    assert_eq!(b.retire(0), (vec![0x100], 6000));
    // Float stereo (8 program bytes a frame, 4 in the stream).
    b.push(0x200, 8000, 4000);
    assert_eq!(b.retire(1000), (vec![], 6000 + 6000));
}

/// A zero rate is MMSYSERR_INVALPARAM only for WAVE_FORMAT_PCM (Wine: dlls/winmm/waveform.c
/// WINMM_OpenDevice checks nSamplesPerSec inside `wFormatTag == WAVE_FORMAT_PCM`); other tags
/// get the format's verdict, WAVERR_BADFORMAT.
#[test]
fn zero_rate_invalparam_only_for_pcm() {
    in_own_process(
        concat!(module_path!(), "::zero_rate_invalparam_only_for_pcm"),
        || {
            let mut ctx = context();
            let (phwo, fmt) = (0x2000, 0x2100);
            let put = |ctx: &mut Context, tag: u16, bits: u16| {
                ctx.memory.write::<u16>(fmt, tag);
                ctx.memory.write::<u16>(fmt + 2, 2);
                ctx.memory.write::<u32>(fmt + 4, 0);
                ctx.memory.write::<u32>(fmt + 8, 0);
                ctx.memory.write::<u16>(fmt + 12, 2 * bits / 8);
                ctx.memory.write::<u16>(fmt + 14, bits);
                ctx.memory.write::<u16>(fmt + 16, 0);
            };
            put(&mut ctx, 1, 16);
            assert_eq!(
                waveOutOpen(&mut ctx, phwo, 0, fmt, 0, 0, WAVE_FORMAT_QUERY),
                MMSYSERR_INVALPARAM
            );
            put(&mut ctx, 3, 32);
            assert_eq!(
                waveOutOpen(&mut ctx, phwo, 0, fmt, 0, 0, WAVE_FORMAT_QUERY),
                WAVERR_BADFORMAT
            );
        },
    );
}
