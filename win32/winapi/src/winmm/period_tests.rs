//! PlaySoundA's no-sound answers as PlaySoundW's (issue 0944). timeBeginPeriod/timeEndPeriod's
//! range (issue 0942) is pause_tests.rs time_period.

use super::*;
use crate::test_util::context;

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
