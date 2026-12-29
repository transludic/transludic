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
// provenance: wine-informed dlls/winmm/joystick.c joyGetNumDevs
#[win32_derive::dllexport(nolock)]
pub fn joyGetNumDevs(_ctx: &mut Context) -> u32 {
    SLOTS
}

/// joyGetDevCapsA: no caps pointer MMSYSERR_INVALPARAM, a size other than JOYCAPSA's or
/// JOYCAPS2A's JOYERR_PARMS, then (no joystick in any slot) JOYERR_PARMS.
// Wine: dlls/winmm/joystick.c joyGetDevCapsA -> joyGetDevCapsW (id ~0: JOYERR_NOERROR, the
// driver's caps; past the slots or no device there: JOYERR_PARMS)
// provenance: wine-informed dlls/winmm/joystick.c joyGetDevCapsA
#[win32_derive::dllexport(nolock)]
pub fn joyGetDevCapsA(ctx: &mut Context, uJoyID: u32, pjc: u32, cbjc: u32) -> u32 {
    if pjc == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if cbjc != SIZEOF_JOYCAPSA && cbjc != SIZEOF_JOYCAPS2A {
        return JOYERR_PARMS;
    }
    if uJoyID == u32::MAX {
        // Wine answers JOYERR_NOERROR with its W caps zeroed but for szRegKey "DINPUT.DLL",
        // converted: JOYCAPSA's szRegKey is at 112 (wMid, wPid, szPname[32], 19 UINTs).
        const REGKEY_AT: usize = 112;
        let mut caps = vec![0u8; cbjc as usize];
        for (d, s) in caps.iter_mut().skip(REGKEY_AT).zip(b"DINPUT.DLL") {
            *d = *s;
        }
        if !crate::guest::write_bytes(&mut ctx.memory, pjc, &caps) {
            crate::guest::bad_pointer("joyGetDevCapsA", pjc);
            return MMSYSERR_INVALPARAM;
        }
        return 0;
    }
    JOYERR_PARMS
}

/// joyGetDevCapsW: no caps pointer MMSYSERR_INVALPARAM, a size other than JOYCAPSW's or
/// JOYCAPS2W's JOYERR_PARMS; then the caps are zeroed but for szRegKey "DINPUT.DLL" (for any id),
/// and id ~0 is JOYERR_NOERROR, any other (no joystick in any slot) JOYERR_PARMS.
// Wine: dlls/winmm/joystick.c joyGetDevCapsW (memset(caps, 0, size); wcscpy(szRegKey,
// L"DINPUT.DLL") before the id is checked; id ~0 JOYERR_NOERROR; past the slots or no device
// there JOYERR_PARMS)
// provenance: wine-informed dlls/winmm/joystick.c joyGetDevCapsW
#[win32_derive::dllexport(nolock)]
pub fn joyGetDevCapsW(ctx: &mut Context, uJoyID: u32, pjc: u32, cbjc: u32) -> u32 {
    /// sizeof(JOYCAPSW), sizeof(JOYCAPS2W); szRegKey's offset (wMid, wPid, szPname[32] WCHARs,
    /// 19 UINTs).
    const SIZEOF_JOYCAPSW: u32 = 728;
    const SIZEOF_JOYCAPS2W: u32 = 776;
    const REGKEY_AT: usize = 144;
    if pjc == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if cbjc != SIZEOF_JOYCAPSW && cbjc != SIZEOF_JOYCAPS2W {
        return JOYERR_PARMS;
    }
    let mut caps = vec![0u8; cbjc as usize];
    let key: Vec<u8> = "DINPUT.DLL"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    for (d, s) in caps.iter_mut().skip(REGKEY_AT).zip(key) {
        *d = s;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, pjc, &caps) {
        crate::guest::bad_pointer("joyGetDevCapsW", pjc);
        return MMSYSERR_INVALPARAM;
    }
    if uJoyID == u32::MAX { 0 } else { JOYERR_PARMS }
}

/// joyGetPosEx: no info MMSYSERR_INVALPARAM; else JOYERR_PARMS (a slot past the 16, a short
/// JOYINFOEX, or no joystick in the slot).
// Wine: dlls/winmm/joystick.c joyGetPosEx
// provenance: wine-informed dlls/winmm/joystick.c joyGetPosEx
#[win32_derive::dllexport(nolock)]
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
// provenance: wine-informed dlls/winmm/joystick.c joyGetPos
#[win32_derive::dllexport(nolock)]
pub fn joyGetPos(_ctx: &mut Context, _uJoyID: u32, pji: u32) -> u32 {
    if pji == 0 {
        return MMSYSERR_INVALPARAM;
    }
    JOYERR_PARMS
}

// provenance: clean tools/wineprobe/jksw_misc.c (Wine 12 run outputs)
#[cfg(test)]
mod tests {
    use super::*;

    /// The probe's joy* lines (deusex-web tools/wineprobe/jksw_misc.c under Wine 12, no
    /// joystick).
    #[test]
    fn joysticks_as_wine() {
        let probe = include_str!("../../../winapi/src/jksw_wine_probe.txt");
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
        // id ~0: the caps zeroed but for szRegKey (the probe fills them with 0xcc first).
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            caps,
            &[0xcc; 404]
        ));
        let r = joyGetDevCapsA(ctx, u32::MAX, caps, SIZEOF_JOYCAPSA);
        let regkey = ctx.memory.read_str(caps + 112);
        let pname0 = ctx.memory.read::<u8>(caps + 4);
        let xmax = ctx.memory.read::<u32>(caps + 40);
        let oem0 = ctx.memory.read::<u8>(caps + 144);
        let got = format!(
            "joydevcaps_minus1 ret={r} regkey={regkey} pname0={pname0} xmax={xmax} oem0={oem0}"
        );
        assert!(probe.lines().any(|l| l == got), "{got}");

        // joyGetDevCapsW: zeroed and szRegKey set before the id is checked.
        assert!(probe.contains("joycaps_sizeof w=728 w2=776"));
        let w = |ctx: &mut Context, name: &str, id: u32| {
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                caps,
                &[0xcc; 728]
            ));
            let r = joyGetDevCapsW(ctx, id, caps, 728);
            let regkey: String = char::decode_utf16(
                (0..32)
                    .map(|i| ctx.memory.read::<u16>(caps + 144 + i * 2))
                    .take_while(|&c| c != 0),
            )
            .map(|c| c.unwrap_or('?'))
            .collect();
            let pname0 = ctx.memory.read::<u16>(caps + 4);
            let xmax = ctx.memory.read::<u32>(caps + 72);
            let oem0 = ctx.memory.read::<u16>(caps + 208);
            let got =
                format!("{name} ret={r} regkey={regkey} pname0={pname0} xmax={xmax} oem0={oem0}");
            assert!(probe.lines().any(|l| l == got), "{got}");
        };
        w(ctx, "joydevcapsw0", 0);
        w(ctx, "joydevcapsw_minus1", u32::MAX);
        assert!(crate::guest::write_bytes(&mut ctx.memory, caps, &[0xcc; 8]));
        let r = joyGetDevCapsW(ctx, 0, caps, 100);
        let got = format!(
            "joydevcapsw_size ret={r} pname0={}",
            ctx.memory.read::<u16>(caps + 4)
        );
        assert!(probe.lines().any(|l| l == got), "{got}");
        assert_eq!(joyGetDevCapsW(ctx, 16, caps, 728), want("joydevcapsw16"));
        assert_eq!(joyGetDevCapsW(ctx, 0, 0, 728), want("joydevcapsw_null"));
    }
}
