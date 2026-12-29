use runtime::Context;

use crate::kernel32::HMODULE;

/// Wine: dlls/winmm/playsound.c PlaySoundW plays a wave file, resource or alias (a NULL
/// sound, or SND_PURGE, stops the current one). No sound is played here: stopping succeeds
/// (nothing plays), anything else fails as Wine's does for a sound it can't open (FALSE),
/// reported.
// provenance: wine-informed dlls/winmm/playsound.c PlaySoundW
#[win32_derive::dllexport(nolock)]
pub fn PlaySoundW(
    _ctx: &mut Context,
    pszSound: u32, /* WSTR */
    _hmod: HMODULE,
    fdwSound: u32, /* SND_FLAGS */
) -> bool {
    if stops(pszSound, fdwSound) {
        return true;
    }
    if fdwSound & SND_ASYNC != 0 {
        // Issue 1255: Wine answers an asynchronous request TRUE once its thread starts.
        crate::faked::faked!("winmm", "PlaySoundW: SND_ASYNC sound not played (TRUE)");
        return true;
    }
    crate::faked::faked!("winmm", "PlaySoundW: no sound played (FALSE)");
    false
}

/// SND_PURGE (mmsystem.h 0x40): stop the sounds playing. Microsoft's current docs call it
/// unsupported; TRUE for it is Wine's behaviour (playsound.c MULTIMEDIA_PlaySound).
const SND_PURGE: u32 = 0x40;

/// SND_ASYNC (mmsystem.h 0x1): play on another thread and return at once. Wine's
/// MULTIMEDIA_PlaySound starts proc_PlaySound on a new thread and returns TRUE without waiting to
/// learn whether the sound opens (a missing sound fails later, on that thread); a synchronous
/// request returns proc_PlaySound's result (FALSE for a sound it can't open).
// Wine: dlls/winmm/playsound.c MULTIMEDIA_PlaySound (fdwSound & SND_ASYNC: CreateThread, TRUE)
const SND_ASYNC: u32 = 0x1;

/// A PlaySound call that only stops sound (no sound named, or SND_PURGE): TRUE, as nothing plays.
// Wine: dlls/winmm/playsound.c MULTIMEDIA_PlaySound (a NULL sound or SND_PURGE: stop, TRUE)
fn stops(sound: u32, flags: u32) -> bool {
    sound == 0 || flags & SND_PURGE != 0
}

// Auxiliary audio devices (CD audio volume) and mixers: there are none. Galaxy asks for them to
// set CD music volume; Wine's answers when it finds no device (each cited below).
const MMSYSERR_BADDEVICEID: u32 = 2;

// Wine: dlls/winmm/winmm.c auxGetNumDevs
#[win32_derive::dllexport(nolock)]
pub fn auxGetNumDevs(_ctx: &mut Context) -> u32 {
    0
}

// provenance: wine-informed dlls/winmm/winmm.c auxGetDevCapsA, auxSetVolume, auxGetVolume (LGPL-2.1-or-later)
const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_INVALPARAM: u32 = 11;

// Wine: dlls/winmm/winmm.c auxGetDevCapsA (no caps: MMSYSERR_INVALPARAM) -> auxGetDevCapsW (no
// such device: MMSYSERR_BADDEVICEID)
// provenance: wine-informed dlls/winmm/winmm.c auxGetDevCapsA
#[win32_derive::dllexport(nolock)]
pub fn auxGetDevCapsA(_ctx: &mut Context, _uDeviceID: u32, pac: u32, _cbac: u32) -> u32 {
    if pac == 0 {
        return MMSYSERR_INVALPARAM;
    }
    MMSYSERR_BADDEVICEID
}

// Wine: dlls/winmm/winmm.c auxSetVolume (no such device: MMSYSERR_INVALHANDLE)
// provenance: wine-informed dlls/winmm/winmm.c auxSetVolume
#[win32_derive::dllexport(nolock)]
pub fn auxSetVolume(_ctx: &mut Context, _uDeviceID: u32, _dwVolume: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// auxGetVolume: no auxiliary device, so MMSYSERR_INVALHANDLE for any id (the volume is left).
// Wine: dlls/winmm/winmm.c auxGetVolume (MMDRV_Get finds no device: MMSYSERR_INVALHANDLE)
// provenance: wine-informed dlls/winmm/winmm.c auxGetVolume
#[win32_derive::dllexport(nolock)]
pub fn auxGetVolume(_ctx: &mut Context, _uDeviceID: u32, _lpdwVolume: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// PlaySoundA: as PlaySoundW, no sound is played: stopping (NULL, SND_PURGE) succeeds, anything else FALSE,
/// reported.
// Wine: dlls/winmm/playsound.c PlaySoundA -> MULTIMEDIA_PlaySound
// provenance: wine-informed dlls/winmm/playsound.c PlaySoundA
#[win32_derive::dllexport(nolock)]
pub fn PlaySoundA(_ctx: &mut Context, pszSound: u32, _hmod: HMODULE, fdwSound: u32) -> bool {
    // As PlaySoundW (issue 0944: it reported success silently).
    if stops(pszSound, fdwSound) {
        return true;
    }
    if fdwSound & SND_ASYNC != 0 {
        // As PlaySoundW (issue 1255).
        crate::faked::faked!("winmm", "PlaySoundA: SND_ASYNC sound not played (TRUE)");
        return true;
    }
    crate::faked::faked!("winmm", "PlaySoundA: no sound played (FALSE)");
    false
}

#[cfg(test)]
// provenance: clean tools/wineprobe/jksw_misc.c (Wine 12 run outputs)
mod aux_mci_tests {
    use super::*;

    fn probe(name: &str) -> u32 {
        include_str!("../../../winapi/src/jksw_wine_probe.txt")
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
        assert_eq!(auxSetVolume(ctx, 0, 0x8000_8000), probe("auxsetvolume0"));
        assert_eq!(auxSetVolume(ctx, 0xffff, 0), probe("auxsetvolume_ff"));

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
        const MCI_OPEN_ELEMENT: u32 = 0x200;
        const MCI_OPEN_ELEMENT_ID: u32 = 0x800;
        // The probe's opens: "cdaudio" by name, MCI_DEVTYPE_CD_AUDIO (516) by id.
        let name = 0x3200;
        assert!(crate::guest::write_cstr(&mut ctx.memory, name, b"cdaudio"));
        ctx.memory.write::<[u32; 5]>(parms, [0, 0, name, 0, 0]);
        assert_eq!(
            mci(ctx, 0, MCI_OPEN, MCI_OPEN_TYPE, parms),
            probe("mci_open_cdaudio")
        );
        ctx.memory.write::<[u32; 5]>(parms, [0, 0, 516, 0, 0]);
        assert_eq!(
            mci(ctx, 0, MCI_OPEN, MCI_OPEN_TYPE | MCI_OPEN_TYPE_ID, parms),
            probe("mci_open_cdaudio_id")
        );
        // MCI_Open's parameter checks.
        ctx.memory.write::<[u32; 5]>(parms, [0; 5]);
        assert_eq!(
            mci(ctx, 0, MCI_OPEN, MCI_OPEN_TYPE, parms),
            probe("mci_open_nulltype")
        );
        ctx.memory.write::<[u32; 5]>(parms, [0, 0, 0x300, 0, 0]);
        assert_eq!(
            mci(ctx, 0, MCI_OPEN, MCI_OPEN_TYPE | MCI_OPEN_TYPE_ID, parms),
            probe("mci_open_badtypeid")
        );
        ctx.memory.write::<[u32; 5]>(parms, [0; 5]);
        assert_eq!(
            mci(ctx, 0, MCI_OPEN, MCI_OPEN_ELEMENT, parms),
            probe("mci_open_nullelement")
        );
        ctx.memory.write::<[u32; 5]>(parms, [0, 0, 0, name, 0]);
        assert_eq!(
            mci(
                ctx,
                0,
                MCI_OPEN,
                MCI_OPEN_ELEMENT | MCI_OPEN_ELEMENT_ID,
                parms
            ),
            probe("mci_open_elementid")
        );
        ctx.memory.write::<[u32; 5]>(parms, [0; 5]);
        assert_eq!(mci(ctx, 0, MCI_OPEN, 0, parms), probe("mci_open_notype"));
        assert!(crate::guest::write_cstr(
            &mut ctx.memory,
            name + 0x40,
            b"cdaudio"
        ));
        ctx.memory
            .write::<[u32; 5]>(parms, [0, 0, name + 0x40, 0, 0]);
        assert_eq!(
            mci(ctx, 0, MCI_OPEN, MCI_OPEN_TYPE | 0x400, parms),
            probe("mci_open_nullalias")
        );
        assert!(crate::guest::write_cstr(
            &mut ctx.memory,
            name + 0x80,
            b"x.zzq"
        ));
        ctx.memory
            .write::<[u32; 5]>(parms, [0, 0, 0, name + 0x80, 0]);
        assert_eq!(
            mci(ctx, 0, MCI_OPEN, MCI_OPEN_ELEMENT, parms),
            probe("mci_open_badext")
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
        assert!(
            include_str!("../../../winapi/src/jksw_wine_probe.txt")
                .contains("mci_sysinfo_cd ret=0 n=7")
        );
        assert_eq!(ctx.memory.read::<u32>(n), 0, "no MCI drivers here");

        // MCI_SysInfo's checks.
        const MCI_SYSINFO_OPEN: u32 = 0x200;
        assert_eq!(
            mci(ctx, 0xffff, MCI_SYSINFO, 0x100, 0),
            probe("mci_sysinfo_null")
        );
        ctx.memory.write::<[u32; 5]>(parms, [0, 0, 4, 0, 0]);
        assert_eq!(
            mci(ctx, 0xffff, MCI_SYSINFO, 0x100, parms),
            probe("mci_sysinfo_noreturn")
        );
        ctx.memory.write::<u32>(n, 0xdead);
        ctx.memory.write::<[u32; 5]>(parms, [0, n, 2, 0, 0]);
        assert_eq!(
            mci(ctx, 0xffff, MCI_SYSINFO, 0x100, parms),
            probe("mci_sysinfo_small")
        );
        assert_eq!(
            ctx.memory.read::<u32>(n),
            0xdead,
            "mci_sysinfo_small n=57005"
        );
        ctx.memory.write::<[u32; 5]>(parms, [0, n, 4, 0, 0]);
        assert_eq!(
            mci(ctx, 0xffff, MCI_SYSINFO, 0x100 | MCI_SYSINFO_OPEN, parms),
            probe("mci_sysinfo_open")
        );
        assert_eq!(ctx.memory.read::<u32>(n), 0, "mci_sysinfo_open n=0");
        // Of one type, on device 0: Wine says 1 CD audio driver (its FIXME's guess); none here.
        ctx.memory.write::<u32>(n, 0xdead);
        ctx.memory.write::<[u32; 5]>(parms, [0, n, 4, 0, 516]);
        assert_eq!(
            mci(ctx, 0, MCI_SYSINFO, 0x100, parms),
            probe("mci_sysinfo_type_cd")
        );
        assert!(
            include_str!("../../../winapi/src/jksw_wine_probe.txt")
                .contains("mci_sysinfo_type_cd ret=0 n=1")
        );
        assert_eq!(ctx.memory.read::<u32>(n), 0, "no CD audio driver here");
        ctx.memory.write::<[u32; 5]>(parms, [0, n, 4, 0, 520]);
        assert_eq!(
            mci(ctx, 0, MCI_SYSINFO, 0x100, parms),
            probe("mci_sysinfo_type_dv")
        );
        assert_eq!(ctx.memory.read::<u32>(n), 0, "mci_sysinfo_type_dv n=0");

        // MCI_SYSINFO's name queries.
        const MCI_SYSINFO_NAME: u32 = 0x400;
        const MCI_SYSINFO_INSTALLNAME: u32 = 0x800;
        let name = 0x3300;
        ctx.memory.write::<[u32; 5]>(parms, [0, name, 64, 1, 0]);
        assert!(
            include_str!("../../../winapi/src/jksw_wine_probe.txt")
                .contains("mci_sysinfo_name1 ret=0 name=MPEGVideo")
        );
        assert_eq!(
            mci(ctx, 0xffff, MCI_SYSINFO, MCI_SYSINFO_NAME, parms),
            probe("mci_sysinfo_name99"),
            "no drivers here to name (Wine names its first, MPEGVideo)"
        );
        ctx.memory.write::<[u32; 5]>(parms, [0, name, 64, 99, 0]);
        assert_eq!(
            mci(ctx, 0xffff, MCI_SYSINFO, MCI_SYSINFO_NAME, parms),
            probe("mci_sysinfo_name99")
        );
        ctx.memory.write::<[u32; 5]>(parms, [0, name, 64, 1, 0]);
        assert_eq!(
            mci(
                ctx,
                0xffff,
                MCI_SYSINFO,
                MCI_SYSINFO_NAME | MCI_SYSINFO_OPEN,
                parms
            ),
            probe("mci_sysinfo_name_open")
        );
        assert_eq!(
            mci(ctx, 0xffff, MCI_SYSINFO, MCI_SYSINFO_INSTALLNAME, parms),
            probe("mci_sysinfo_installname_all")
        );
        assert_eq!(
            mci(ctx, 1, MCI_SYSINFO, MCI_SYSINFO_INSTALLNAME, parms),
            probe("mci_sysinfo_installname_dev")
        );
        ctx.memory.write::<[u32; 5]>(parms, [0, name, 64, 2, 516]);
        assert_eq!(
            mci(ctx, 0, MCI_SYSINFO, MCI_SYSINFO_NAME, parms),
            probe("mci_sysinfo_name_type_cd2")
        );
        assert_eq!(
            mci(ctx, 0xffff, MCI_SYSINFO, 0, parms),
            probe("mci_sysinfo_noflag")
        );
    }
}

#[cfg(test)]
#[path = "aux_tests.rs"]
mod aux_tests;
