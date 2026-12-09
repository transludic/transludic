//! Joysticks: none are attached. Wine's joystick table has 16 slots (joyGetNumDevs), each empty
//! here, so every query of one is JOYERR_PARMS, as Wine answers for a slot with no device.

use runtime::Context;

// provenance: wine-informed dlls/winmm/joystick.c joyGetNumDevs, joyGetDevCapsA, joyGetPosEx, joyGetPos (LGPL-2.1-or-later)
const MMSYSERR_INVALPARAM: u32 = 11;
const JOYERR_PARMS: u32 = 165;
/// Wine's `joysticks` array: the slots joyGetNumDevs reports.
const SLOTS: u32 = 16;
/// sizeof(JOYCAPSA) and sizeof(JOYCAPS2A) (three GUIDs more), sizeof(JOYINFOEX).
const SIZEOF_JOYCAPSA: u32 = 404;
const SIZEOF_JOYCAPS2A: u32 = 452;
const SIZEOF_JOYINFOEX: u32 = 52;

/// joyGetNumDevs: the slots the driver has, not the joysticks attached: 16.
// Wine: dlls/winmm/joystick.c joyGetNumDevs (ARRAY_SIZE(joysticks))
#[win32_derive::dllexport]
pub fn joyGetNumDevs(_ctx: &mut Context) -> u32 {
    SLOTS
}

/// joyGetDevCapsA: no caps pointer MMSYSERR_INVALPARAM, a size other than JOYCAPSA's or
/// JOYCAPS2A's JOYERR_PARMS, then (no joystick in any slot) JOYERR_PARMS.
// Wine: dlls/winmm/joystick.c joyGetDevCapsA -> joyGetDevCapsW (id ~0: JOYERR_NOERROR, the
// driver's caps; past the slots or no device there: JOYERR_PARMS)
#[win32_derive::dllexport]
pub fn joyGetDevCapsA(ctx: &mut Context, uJoyID: u32, pjc: u32, cbjc: u32) -> u32 {
    if pjc == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if cbjc != SIZEOF_JOYCAPSA && cbjc != SIZEOF_JOYCAPS2A {
        return JOYERR_PARMS;
    }
    if uJoyID == u32::MAX {
        // Wine answers JOYERR_NOERROR and copies its (unset) W caps: zeroes here.
        if !crate::guest::write_bytes(&mut ctx.memory, pjc, &vec![0; cbjc as usize]) {
            crate::guest::bad_pointer("joyGetDevCapsA", pjc);
            return MMSYSERR_INVALPARAM;
        }
        return 0;
    }
    JOYERR_PARMS
}

/// joyGetPosEx: no info MMSYSERR_INVALPARAM; else JOYERR_PARMS (a slot past the 16, a short
/// JOYINFOEX, or no joystick in the slot).
// Wine: dlls/winmm/joystick.c joyGetPosEx
#[win32_derive::dllexport]
pub fn joyGetPosEx(ctx: &mut Context, _uJoyID: u32, pji: u32) -> u32 {
    if pji == 0 {
        return MMSYSERR_INVALPARAM;
    }
    // Wine reads info->dwSize (a bad pointer faults there). A slot past the 16 or a dwSize
    // under SIZEOF_JOYINFOEX is JOYERR_PARMS, and so is every slot, none having a device.
    if crate::Ptr::<u32>::new(pji).read(&ctx.memory).is_none() {
        crate::guest::bad_pointer("joyGetPosEx", pji);
        return MMSYSERR_INVALPARAM;
    }
    JOYERR_PARMS
}

/// joyGetPos: joyGetPosEx's answer for X, Y, Z and the buttons; the JOYINFO is left alone on
/// failure (always, with no joystick).
// Wine: dlls/winmm/joystick.c joyGetPos (no info: MMSYSERR_INVALPARAM; joyGetPosEx's error)
#[win32_derive::dllexport]
pub fn joyGetPos(_ctx: &mut Context, _uJoyID: u32, pji: u32) -> u32 {
    if pji == 0 {
        return MMSYSERR_INVALPARAM;
    }
    JOYERR_PARMS
}

// provenance: clean tools/wineprobe/jksw_misc.c (Wine 12 run outputs) (LGPL-2.1-or-later)
#[cfg(test)]
mod tests {
    use super::*;

    /// The probe's joy* lines (deusex-web tools/wineprobe/jksw_misc.c under Wine 12, no
    /// joystick).
    #[test]
    fn joysticks_as_wine() {
        let probe = include_str!("../jksw_wine_probe.txt");
        let want = |name: &str| -> u32 {
            probe
                .lines()
                .find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix(" ret=")))
                .unwrap_or_else(|| panic!("no {name}"))
                .parse()
                .unwrap()
        };
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        let info = 0x2000;
        ctx.memory.write::<[u32; 4]>(info, [0xcccc_cccc; 4]);
        assert_eq!(joyGetPos(ctx, 0, info), want("joygetpos0"));
        assert_eq!(
            ctx.memory.read::<[u32; 4]>(info),
            [0xcccc_cccc; 4],
            "joygetpos_data"
        );
        assert_eq!(joyGetPos(ctx, 1, info), want("joygetpos1"));
        assert_eq!(joyGetPos(ctx, 16, info), want("joygetpos16"));
        assert_eq!(joyGetPos(ctx, 0, 0), want("joygetpos_null"));
        assert_eq!(joyGetNumDevs(ctx), want("joynumdevs"));
        ctx.memory.write::<u32>(info, SIZEOF_JOYINFOEX);
        assert_eq!(joyGetPosEx(ctx, 0, info), want("joygetposex0"));
        assert_eq!(joyGetPosEx(ctx, 16, info), want("joygetposex16"));
        ctx.memory.write::<u32>(info, 8);
        assert_eq!(joyGetPosEx(ctx, 0, info), want("joygetposex_small"));
        assert_eq!(joyGetPosEx(ctx, 0, 0), want("joygetposex_null"));
        let caps = 0x3000;
        assert!(probe.contains(&format!("joycaps_sizeof a={SIZEOF_JOYCAPSA}")));
        assert_eq!(
            joyGetDevCapsA(ctx, 0, caps, SIZEOF_JOYCAPSA),
            want("joydevcaps0")
        );
        assert_eq!(joyGetDevCapsA(ctx, 0, caps, 100), want("joydevcaps_size"));
        assert_eq!(
            joyGetDevCapsA(ctx, 16, caps, SIZEOF_JOYCAPSA),
            want("joydevcaps16")
        );
        assert_eq!(
            joyGetDevCapsA(ctx, 0, 0, SIZEOF_JOYCAPSA),
            want("joydevcaps_null")
        );
    }
}
