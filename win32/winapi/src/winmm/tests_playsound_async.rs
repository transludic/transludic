//! Issue 1255: an SND_ASYNC PlaySound returns TRUE without waiting to learn whether the sound
//! opens, as Wine's MULTIMEDIA_PlaySound does (dlls/winmm/playsound.c: the SND_ASYNC arm starts
//! proc_PlaySound on a new thread and returns TRUE); a synchronous one for a sound that can't be
//! opened stays FALSE.

use super::*;
use crate::test_util::context;

const SND_ASYNC: u32 = 0x1;
const SND_NODEFAULT: u32 = 0x2;
const SND_FILENAME: u32 = 0x2_0000;

#[test]
fn play_sound_async_is_true() {
    let mut ctx = context();
    let a = 0x3000;
    ctx.memory.write::<[u8; 12]>(a, *b"nosuch.wav\0\0");
    let w = 0x3100;
    for (i, c) in "nosuch.wav\0".encode_utf16().enumerate() {
        ctx.memory.write::<u16>(w + 2 * i as u32, c);
    }
    let flags = SND_ASYNC | SND_NODEFAULT | SND_FILENAME;
    assert!(PlaySoundA(&mut ctx, a, 0, flags));
    assert!(PlaySoundW(&mut ctx, w, 0, flags));
    // Synchronous: the sound is played (and fails) before PlaySound returns.
    assert!(!PlaySoundA(&mut ctx, a, 0, SND_NODEFAULT | SND_FILENAME));
    assert!(!PlaySoundW(&mut ctx, w, 0, SND_NODEFAULT | SND_FILENAME));
}
