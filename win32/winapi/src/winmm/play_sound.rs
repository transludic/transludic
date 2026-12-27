// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// sndPlaySoundA, sndPlaySoundW follow Wine's dlls/winmm/playsound.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/winmm/playsound.c:
//   Copyright 1993 Martin Ayotte
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! PlaySound, ordinal 2 (PlaySoundA), and sndPlaySoundA/W.
// provenance-default: wine-informed (dlls/winmm/winmm.spec, dlls/winmm/playsound.c)

use crate::kernel32::HMODULE;
use runtime::Context;

/// Flags accepted by sndPlaySoundA/W before forwarding to PlaySoundA/W
/// (SND_RESOURCE | SND_ALIAS_ID | SND_FILENAME | SND_ASYNC | SND_LOOP | SND_MEMORY |
/// SND_NODEFAULT | SND_NOSTOP | SND_SYNC; notably masks out SND_PURGE).
// Wine: dlls/winmm/playsound.c sndPlaySoundA, sndPlaySoundW
const SND_PLAY_SOUND_MASK: u32 = 0x0004_0004 // SND_RESOURCE
    | 0x0011_0000 // SND_ALIAS_ID
    | 0x0002_0000 // SND_FILENAME
    | 0x0000_0001 // SND_ASYNC
    | 0x0000_0008 // SND_LOOP
    | 0x0000_0004 // SND_MEMORY
    | 0x0000_0002 // SND_NODEFAULT
    | 0x0000_0010; // SND_NOSTOP

/// PlaySound: PlaySoundA, so no sound plays here: stopping succeeds, an SND_ASYNC sound is
/// TRUE unplayed and anything else FALSE, each reported as faked by PlaySoundA.
// Wine: dlls/winmm/winmm.spec "@ stdcall PlaySound(ptr long long) PlaySoundA"
#[win32_derive::dllexport(nolock)]
pub fn PlaySound(ctx: &mut Context, pszSound: u32, hmod: HMODULE, fdwSound: u32) -> bool {
    super::PlaySoundA(ctx, pszSound, hmod, fdwSound)
}

/// Ordinal 2: PlaySoundA exported by ordinal in winmm.dll.
// Wine: dlls/winmm/winmm.spec "2 stdcall -noname PlaySoundA(ptr long long)"
#[win32_derive::dllexport]
pub fn ordinal2(ctx: &mut Context, pszSound: u32, hmod: HMODULE, fdwSound: u32) -> bool {
    super::PlaySoundA(ctx, pszSound, hmod, fdwSound)
}

/// sndPlaySoundA: masks flags to the sndPlaySound subset and forwards to PlaySoundA(pszSound, 0, flags).
// Wine: dlls/winmm/playsound.c sndPlaySoundA
// provenance: wine-port dlls/winmm/playsound.c sndPlaySoundA (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn sndPlaySoundA(ctx: &mut Context, pszSound: u32, fuSound: u32) -> bool {
    super::PlaySoundA(ctx, pszSound, 0, fuSound & SND_PLAY_SOUND_MASK)
}

/// sndPlaySoundW: masks flags to the sndPlaySound subset and forwards to PlaySoundW(pszSound, 0, flags).
// Wine: dlls/winmm/playsound.c sndPlaySoundW
// provenance: wine-port dlls/winmm/playsound.c sndPlaySoundW (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn sndPlaySoundW(ctx: &mut Context, pszSound: u32, fuSound: u32) -> bool {
    super::PlaySoundW(ctx, pszSound, 0, fuSound & SND_PLAY_SOUND_MASK)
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
