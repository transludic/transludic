//! timeBeginPeriod/timeEndPeriod's range (issue 0942). Wine: dlls/kernel32/sync.c
//! timeBeginPeriod (MMSYSTIME_MININTERVAL 1 .. MMSYSTIME_MAXINTERVAL 65535, else
//! TIMERR_NOCANDO); PlaySoundA's no-sound answers as PlaySoundW's (issue 0944).

use super::*;
use crate::test_util::context;

#[test]
fn period_range_as_wine() {
    let mut ctx = context();
    for p in [0, 65536, u32::MAX] {
        assert_eq!(timeBeginPeriod(&mut ctx, p), 97);
        assert_eq!(timeEndPeriod(&mut ctx, p), 97);
    }
    for p in [1, 10, 65535] {
        assert_eq!(timeBeginPeriod(&mut ctx, p), 0);
        assert_eq!(timeEndPeriod(&mut ctx, p), 0);
    }
}

#[test]
fn play_sound_a_as_play_sound_w() {
    let mut ctx = context();
    let name = 0x3000;
    ctx.memory.write::<[u8; 4]>(name, *b"ding");
    assert!(PlaySoundA(&mut ctx, 0, 0, 0));
    assert!(!PlaySoundA(&mut ctx, name, 0, 0));
    // SND_PURGE with a name stops sound: TRUE (Wine: playsound.c MULTIMEDIA_PlaySound).
    assert!(PlaySoundA(&mut ctx, name, 0, 0x40));
    assert!(PlaySoundW(&mut ctx, name, 0, 0x40));
    assert!(!PlaySoundW(&mut ctx, name, 0, 0));
}
