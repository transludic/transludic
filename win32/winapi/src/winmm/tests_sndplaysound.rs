// SPDX-License-Identifier: Apache-2.0
//! sndPlaySoundA, sndPlaySoundW, and ordinal 2 (PlaySoundA).
// Wine: dlls/winmm/playsound.c sndPlaySoundA, sndPlaySoundW; dlls/winmm/winmm.spec

use super::*;

const SND_ASYNC: u32 = 0x1;
const SND_NODEFAULT: u32 = 0x2;
const SND_PURGE: u32 = 0x40;
const SND_FILENAME: u32 = 0x2_0000;

#[test]
fn snd_play_sound_and_ordinal2() {
    let mut ctx = crate::test_util::context();
    let a = 0x3000;
    let w = 0x3100;
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        a,
        b"nosuch.wav\0"
    ));
    let wide: Vec<u8> = "nosuch.wav\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, w, &wide));

    // NULL stops sound -> TRUE.
    assert!(sndPlaySoundA(&mut ctx, 0, 0));
    assert!(sndPlaySoundW(&mut ctx, 0, 0));

    // SND_ASYNC returns TRUE without playing.
    assert!(sndPlaySoundA(
        &mut ctx,
        a,
        SND_ASYNC | SND_NODEFAULT | SND_FILENAME
    ));
    assert!(sndPlaySoundW(
        &mut ctx,
        w,
        SND_ASYNC | SND_NODEFAULT | SND_FILENAME
    ));

    // Synchronous missing sound returns FALSE.
    assert!(!sndPlaySoundA(&mut ctx, a, SND_NODEFAULT | SND_FILENAME));
    assert!(!sndPlaySoundW(&mut ctx, w, SND_NODEFAULT | SND_FILENAME));

    // sndPlaySoundA/W mask out SND_PURGE, so a non-NULL sound with SND_PURGE is NOT treated as
    // a stop (unlike PlaySoundA/W).
    assert!(!sndPlaySoundA(&mut ctx, a, SND_PURGE));
    assert!(!sndPlaySoundW(&mut ctx, w, SND_PURGE));
    assert!(PlaySoundA(&mut ctx, a, 0, SND_PURGE));

    // ordinal2 matches PlaySoundA.
    assert!(ordinal2(&mut ctx, 0, 0, SND_PURGE));
    assert!(ordinal2(&mut ctx, a, 0, SND_PURGE));
    assert!(ordinal2(
        &mut ctx,
        a,
        0,
        SND_ASYNC | SND_NODEFAULT | SND_FILENAME
    ));
    assert!(!ordinal2(&mut ctx, a, 0, SND_NODEFAULT | SND_FILENAME));
}
