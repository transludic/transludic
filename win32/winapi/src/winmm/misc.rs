use runtime::Context;

use crate::kernel32::HMODULE;

/// Wine: dlls/winmm/playsound.c PlaySoundW plays a wave file, resource or alias (a NULL
/// sound stops the current one). No sound is played here: stopping succeeds (nothing plays),
/// anything else fails as Wine's does for a sound it can't open (FALSE), reported.
// provenance: wine-informed dlls/winmm/playsound.c PlaySoundW
#[win32_derive::dllexport]
pub fn PlaySoundW(
    _ctx: &mut Context,
    pszSound: u32, /* WSTR */
    _hmod: HMODULE,
    _fdwSound: u32, /* SND_FLAGS */
) -> bool {
    if pszSound == 0 {
        return true;
    }
    crate::faked::faked!("winmm", "PlaySoundW: no sound played (FALSE)");
    false
}

// Auxiliary audio devices (CD audio volume) and mixers: there are none. Galaxy asks for them to
// set CD music volume; MMSYSERR_BADDEVICEID (2) for any device id.
const MMSYSERR_BADDEVICEID: u32 = 2;

#[win32_derive::dllexport]
pub fn auxGetNumDevs(_ctx: &mut Context) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn auxGetDevCapsA(_ctx: &mut Context, _uDeviceID: u32, _pac: u32, _cbac: u32) -> u32 {
    MMSYSERR_BADDEVICEID
}

#[win32_derive::dllexport]
pub fn auxSetVolume(_ctx: &mut Context, _uDeviceID: u32, _dwVolume: u32) -> u32 {
    MMSYSERR_BADDEVICEID
}

#[win32_derive::dllexport]
pub fn mixerGetNumDevs(_ctx: &mut Context) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn mixerGetDevCapsA(_ctx: &mut Context, _uMxId: u32, _pmxcaps: u32, _cbmxcaps: u32) -> u32 {
    MMSYSERR_BADDEVICEID
}

#[win32_derive::dllexport]
pub fn mixerGetLineInfoA(_ctx: &mut Context, _hmxobj: u32, _pmxl: u32, _fdwInfo: u32) -> u32 {
    MMSYSERR_BADDEVICEID
}

#[win32_derive::dllexport]
pub fn mixerGetControlDetailsA(
    _ctx: &mut Context,
    _hmxobj: u32,
    _pmxcd: u32,
    _fdwDetails: u32,
) -> u32 {
    MMSYSERR_BADDEVICEID
}

#[win32_derive::dllexport]
pub fn mixerSetControlDetails(
    _ctx: &mut Context,
    _hmxobj: u32,
    _pmxcd: u32,
    _fdwDetails: u32,
) -> u32 {
    MMSYSERR_BADDEVICEID
}

/// PlaySoundA: system sounds aren't played (id Tech 4 plays none it needs); reported as played.
#[win32_derive::dllexport]
pub fn PlaySoundA(_ctx: &mut Context, _pszSound: u32, _hmod: HMODULE, _fdwSound: u32) -> bool {
    true
}
