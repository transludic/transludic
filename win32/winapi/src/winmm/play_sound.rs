//! PlaySound (Crysis imports it by this name): winmm.dll's PlaySoundA under a second name.
// provenance-default: wine-informed (dlls/winmm/winmm.spec: PlaySound is PlaySoundA)

use crate::kernel32::HMODULE;
use runtime::Context;

/// PlaySound: PlaySoundA, so no sound plays here: stopping succeeds, an SND_ASYNC sound is
/// TRUE unplayed and anything else FALSE, each reported as faked by PlaySoundA.
// Wine: dlls/winmm/winmm.spec "@ stdcall PlaySound(ptr long long) PlaySoundA"
#[win32_derive::dllexport(nolock)]
pub fn PlaySound(ctx: &mut Context, pszSound: u32, hmod: HMODULE, fdwSound: u32) -> bool {
    super::PlaySoundA(ctx, pszSound, hmod, fdwSound)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SND_ASYNC: u32 = 0x1;
    const SND_NODEFAULT: u32 = 0x2;
    const SND_PURGE: u32 = 0x40;
    const SND_FILENAME: u32 = 0x2_0000;

    /// Wine's dlls/winmm/tests/wave.c test_PlaySound: PlaySound is PlaySoundA (the same function
    /// as ordinal 2), so it answers as PlaySoundA does: (NULL, SND_PURGE) stops, TRUE; an
    /// SND_ASYNC sound returns TRUE before it opens (MULTIMEDIA_PlaySound's async arm, issue
    /// 1255); a synchronous file that can't be opened is FALSE.
    #[test]
    fn play_sound_is_play_sound_a() {
        let mut ctx = crate::test_util::context();
        let a = 0x3000;
        crate::guest::write_bytes(&mut ctx.memory, a, b"nosuch.wav\0");
        let cases = [
            (0, SND_PURGE, true),
            (0, 0, true),
            (a, SND_ASYNC | SND_NODEFAULT | SND_FILENAME, true),
            (a, SND_NODEFAULT | SND_FILENAME, false),
        ];
        for (sound, flags, want) in cases {
            assert_eq!(
                PlaySound(&mut ctx, sound, 0, flags),
                want,
                "{sound:#x} {flags:#x}"
            );
            assert_eq!(
                super::super::PlaySoundA(&mut ctx, sound, 0, flags),
                want,
                "PlaySoundA {sound:#x} {flags:#x}"
            );
        }
    }
}
