use runtime::Context;

use crate::kernel32::HMODULE;

#[win32_derive::dllexport]
pub fn PlaySoundW(
    _ctx: &mut Context,
    _pszSound: u32, /* WSTR */
    _hmod: HMODULE,
    _fdwSound: u32, /* SND_FLAGS */
) -> bool {
    todo!()
}

// Auxiliary audio devices (CD audio volume) and mixers: there are none. Galaxy asks for them to
// set CD music volume; Wine's answers when it finds no device (each cited below).
const MMSYSERR_BADDEVICEID: u32 = 2;

#[win32_derive::dllexport]
pub fn auxGetNumDevs(_ctx: &mut Context) -> u32 {
    0
}

// provenance: wine-informed dlls/winmm/winmm.c auxGetDevCapsA, auxSetVolume, auxGetVolume (LGPL-2.1-or-later)
const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_INVALPARAM: u32 = 11;

// Wine: dlls/winmm/winmm.c auxGetDevCapsA (no caps: MMSYSERR_INVALPARAM) -> auxGetDevCapsW (no
// such device: MMSYSERR_BADDEVICEID)
#[win32_derive::dllexport]
pub fn auxGetDevCapsA(_ctx: &mut Context, _uDeviceID: u32, pac: u32, _cbac: u32) -> u32 {
    if pac == 0 {
        return MMSYSERR_INVALPARAM;
    }
    MMSYSERR_BADDEVICEID
}

// Wine: dlls/winmm/winmm.c auxSetVolume (no such device: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport]
pub fn auxSetVolume(_ctx: &mut Context, _uDeviceID: u32, _dwVolume: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// auxGetVolume: no auxiliary device, so MMSYSERR_INVALHANDLE for any id (the volume is left).
// Wine: dlls/winmm/winmm.c auxGetVolume (MMDRV_Get finds no device: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport]
pub fn auxGetVolume(_ctx: &mut Context, _uDeviceID: u32, _lpdwVolume: u32) -> u32 {
    MMSYSERR_INVALHANDLE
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

#[cfg(test)]
// provenance: clean tools/wineprobe/jksw_misc.c (Wine 12 run outputs) (LGPL-2.1-or-later)
mod aux_mci_tests {
    use super::*;

    fn probe(name: &str) -> u32 {
        include_str!("../jksw_wine_probe.txt")
            .lines()
            .find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix(" ret=")))
            .and_then(|r| r.split(' ').next())
            .unwrap_or_else(|| panic!("no {name}"))
            .parse()
            .unwrap()
    }

    /// No auxiliary devices and no MCI drivers, as Wine 12 answers on a machine without them
    /// (deusex-web tools/wineprobe/jksw_misc.c).
    #[test]
    fn aux_and_mci_as_wine() {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        let v = 0x2000;
        ctx.memory.write::<u32>(v, 0xdead_beef);
        assert_eq!(auxGetNumDevs(ctx), probe("auxnumdevs"));
        assert_eq!(auxGetVolume(ctx, 0, v), probe("auxgetvolume0"));
        assert_eq!(
            ctx.memory.read::<u32>(v),
            0xdead_beef,
            "auxgetvolume0 v=deadbeef"
        );
        assert_eq!(auxGetVolume(ctx, 0, 0), probe("auxgetvolume_null"));
        assert_eq!(auxGetVolume(ctx, 0xffff, v), probe("auxgetvolume_ff"));

        let mci = super::super::mciSendCommandA;
        let parms = 0x3000;
        ctx.memory.write::<[u32; 5]>(parms, [0; 5]);
        const MCI_OPEN: u32 = 0x803;
        const MCI_CLOSE: u32 = 0x804;
        const MCI_PLAY: u32 = 0x806;
        const MCI_STOP: u32 = 0x808;
        const MCI_SYSINFO: u32 = 0x810;
        const MCI_OPEN_TYPE: u32 = 0x2000;
        const MCI_OPEN_TYPE_ID: u32 = 0x1000;
        const MCI_WAIT: u32 = 2;
        assert_eq!(
            mci(ctx, 0, MCI_OPEN, MCI_OPEN_TYPE, parms),
            probe("mci_open_cdaudio")
        );
        assert_eq!(
            mci(ctx, 0, MCI_OPEN, MCI_OPEN_TYPE | MCI_OPEN_TYPE_ID, parms),
            probe("mci_open_cdaudio_id")
        );
        assert_eq!(mci(ctx, 1, MCI_PLAY, 0, 0), probe("mci_play_baddev"));
        assert_eq!(mci(ctx, 1, MCI_STOP, 0, 0), probe("mci_stop_baddev"));
        assert_eq!(mci(ctx, 1, MCI_CLOSE, 0, 0), probe("mci_close_baddev"));
        assert_eq!(
            mci(ctx, 0xffff, MCI_CLOSE, MCI_WAIT, 0),
            probe("mci_close_all")
        );
        // MCI_SYSINFO_QUANTITY into a DWORD (lpstrReturn, dwRetSize 4): Wine's answer, 0; its
        // count (7, the drivers it installs) is where we differ (faked: no drivers here).
        let n = 0x3100;
        ctx.memory.write::<u32>(n, 0xdead);
        ctx.memory.write::<[u32; 5]>(parms, [0, n, 4, 0, 516]);
        assert_eq!(
            mci(ctx, 0xffff, MCI_SYSINFO, 0x100, parms),
            probe("mci_sysinfo_cd")
        );
        assert!(include_str!("../jksw_wine_probe.txt").contains("mci_sysinfo_cd ret=0 n=7"));
        assert_eq!(ctx.memory.read::<u32>(n), 0, "no MCI drivers here");
    }
}
