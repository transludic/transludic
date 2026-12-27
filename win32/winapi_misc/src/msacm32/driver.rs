// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// acmFormatEnumA follows Wine's dlls/msacm32/format.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/msacm32/format.c:
//   Copyright 1998  Patrik Stridvall
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! ACM driver management and format enumeration (`acmDriverAddA`, `acmDriverClose`,
//! `acmDriverDetailsA`, `acmDriverEnum`, `acmDriverOpen`, `acmFormatEnumA`, `DriverProc`).
//! Consistent with `acmMetrics` (0 installable codecs reported), no external ACM drivers are
//! registered or opened.
// provenance-default: wine-informed

use super::{
    MMSYSERR_INVALFLAG, MMSYSERR_INVALHANDLE, MMSYSERR_INVALPARAM, MMSYSERR_NOERROR,
    MMSYSERR_NOTSUPPORTED,
};
use runtime::Context;

const ACM_DRIVERADDF_FUNCTION: u32 = 0x0000_0003;
const ACM_DRIVERADDF_NOTIFYHWND: u32 = 0x0000_0004;
const ACM_DRIVERADDF_GLOBAL: u32 = 0x0000_0008;
const ACM_DRIVERADDF_VALID_MASK: u32 =
    ACM_DRIVERADDF_FUNCTION | ACM_DRIVERADDF_NOTIFYHWND | ACM_DRIVERADDF_GLOBAL;

const ACM_DRIVERENUMF_NOLOCAL: u32 = 0x4000_0000;
const ACM_DRIVERENUMF_DISABLED: u32 = 0x8000_0000;

/// sizeof(ACMFORMATDETAILSA) on 32-bit Windows: 6 DWORDs + CHAR[128].
const SIZEOF_ACMFORMATDETAILSA: u32 = 152;
/// Matches `acmMetrics(ACM_METRIC_MAX_SIZE_FORMAT)` in `msacm32.rs`.
const ACM_MAX_SIZE_FORMAT: u32 = 64;
const ACM_FORMATENUMF_WFORMATTAG: u32 = 0x0001_0000;
const ACM_FORMATENUMF_HARDWARE: u32 = 0x0040_0000;
const ACM_FORMATENUMF_INPUT: u32 = 0x0080_0000;
const ACM_FORMATENUMF_OUTPUT: u32 = 0x0100_0000;

const DRV_LOAD: u32 = 1;
const DRV_ENABLE: u32 = 2;
const DRV_OPEN: u32 = 3;
const DRV_CLOSE: u32 = 4;
const DRV_DISABLE: u32 = 5;
const DRV_FREE: u32 = 6;
const DRV_QUERYCONFIGURE: u32 = 7;
const DRV_INSTALL: u32 = 9;
const DRV_REMOVE: u32 = 10;
const DRVCNF_RESTART: i32 = 2;
const ACMDM_DRIVER_NOTIFY: u32 = 0x6001;

fn read_u32(ctx: &Context, addr: u32) -> Option<u32> {
    crate::guest::user_bytes(&ctx.memory, addr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

/// acmDriverAddA: validates parameters and flags, zeros `*phadid`, and refuses dynamically adding
/// ACM drivers with `MMSYSERR_NOTSUPPORTED`.
// provenance: wine-informed dlls/msacm32/driver.c acmDriverAddA
// Wine: dlls/msacm32/driver.c acmDriverAddA (!phadid -> INVALPARAM; bad flags -> INVALFLAG)
#[win32_derive::dllexport]
pub fn acmDriverAddA(
    ctx: &mut Context,
    phadid: u32,
    hinstModule: u32,
    lParam: u32,
    dwPriority: u32,
    fdwAdd: u32,
) -> u32 {
    let _ = (hinstModule, dwPriority);
    if phadid == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if (fdwAdd & !ACM_DRIVERADDF_VALID_MASK) != 0 {
        return MMSYSERR_INVALFLAG;
    }
    if (fdwAdd & ACM_DRIVERADDF_FUNCTION) != 0 && (fdwAdd & ACM_DRIVERADDF_NOTIFYHWND) != 0 {
        return MMSYSERR_INVALFLAG;
    }
    if lParam == 0 {
        return MMSYSERR_INVALPARAM;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, phadid, &0u32.to_le_bytes());
    crate::faked::faked!(
        "msacm32",
        "acmDriverAddA: MMSYSERR_NOTSUPPORTED (dynamic ACM driver registration not supported)"
    );
    MMSYSERR_NOTSUPPORTED
}

/// acmDriverEnum: enumerates installed ACM drivers (none are registered here), validating
/// callback and flags first.
// provenance: wine-informed dlls/msacm32/driver.c acmDriverEnum
// Wine: dlls/msacm32/driver.c acmDriverEnum (!fnCallback -> INVALPARAM; unknown flags -> INVALFLAG)
#[win32_derive::dllexport]
pub fn acmDriverEnum(_ctx: &mut Context, fnCallback: u32, dwInstance: u32, fdwEnum: u32) -> u32 {
    let _ = dwInstance;
    if fnCallback == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if (fdwEnum & !(ACM_DRIVERENUMF_NOLOCAL | ACM_DRIVERENUMF_DISABLED)) != 0 {
        return MMSYSERR_INVALFLAG;
    }
    crate::faked::faked!(
        "msacm32",
        "acmDriverEnum: 0 drivers enumerated (consistent with acmMetrics)"
    );
    MMSYSERR_NOERROR
}

/// acmDriverOpen: no installable ACM driver IDs exist, so returns `MMSYSERR_INVALHANDLE` after
/// validating `phad` and `fdwOpen`.
// provenance: wine-informed dlls/msacm32/driver.c acmDriverOpen
// Wine: dlls/msacm32/driver.c acmDriverOpen (!phad -> INVALPARAM; fdwOpen != 0 -> INVALFLAG; unknown hadid -> INVALHANDLE)
#[win32_derive::dllexport]
pub fn acmDriverOpen(ctx: &mut Context, phad: u32, hadid: u32, fdwOpen: u32) -> u32 {
    let _ = hadid;
    if phad == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if fdwOpen != 0 {
        return MMSYSERR_INVALFLAG;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, phad, &0u32.to_le_bytes());
    crate::faked::faked!(
        "msacm32",
        "acmDriverOpen: MMSYSERR_INVALHANDLE (no installable ACM drivers)"
    );
    MMSYSERR_INVALHANDLE
}

/// acmDriverClose: no ACM driver handles are open, so validates `fdwClose` and returns
/// `MMSYSERR_INVALHANDLE`.
// provenance: wine-informed dlls/msacm32/driver.c acmDriverClose
// Wine: dlls/msacm32/driver.c acmDriverClose (fdwClose != 0 -> INVALFLAG; unknown had -> INVALHANDLE)
#[win32_derive::dllexport]
pub fn acmDriverClose(_ctx: &mut Context, had: u32, fdwClose: u32) -> u32 {
    let _ = had;
    if fdwClose != 0 {
        return MMSYSERR_INVALFLAG;
    }
    MMSYSERR_INVALHANDLE
}

/// acmDriverDetailsA: validates `padd`, `cbStruct`, and `fdwDetails`, then fails with
/// `MMSYSERR_INVALHANDLE` because no installable ACM drivers exist.
// provenance: wine-informed dlls/msacm32/driver.c acmDriverDetailsA
// Wine: dlls/msacm32/driver.c acmDriverDetailsA (!padd || cbStruct < 4 -> INVALPARAM; fdwDetails != 0 -> INVALFLAG; unknown hadid -> INVALHANDLE)
#[win32_derive::dllexport]
pub fn acmDriverDetailsA(ctx: &mut Context, hadid: u32, padd: u32, fdwDetails: u32) -> u32 {
    let _ = hadid;
    if padd == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if read_u32(ctx, padd).unwrap_or(0) < 4 {
        return MMSYSERR_INVALPARAM;
    }
    if fdwDetails != 0 {
        return MMSYSERR_INVALFLAG;
    }
    crate::faked::faked!(
        "msacm32",
        "acmDriverDetailsA: MMSYSERR_INVALHANDLE (no installable ACM drivers)"
    );
    MMSYSERR_INVALHANDLE
}

fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    bytes
        .get(off..off.saturating_add(4))
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes)
}

fn read_u16(ctx: &Context, addr: u32) -> Option<u16> {
    crate::guest::user_bytes(&ctx.memory, addr, 2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
}

/// acmFormatEnumA: validates `pafd`, `fnCallback`, `cbStruct`, `fdwSupport`, `pwfx`, `cbwfx`,
/// `fdwEnum` combinations, and `had`. With no external drivers registered, returns
/// `MMSYSERR_NOERROR` without invoking the callback.
// provenance: wine-port dlls/msacm32/format.c acmFormatEnumW (LGPL-2.1-or-later)
// Wine: dlls/msacm32/format.c:666-718 acmFormatEnumW (!pafd || !fnCallback ||
// cbStruct < sizeof(ACMFORMATDETAILSA) || fdwSupport != 0 || !pwfx ||
// (HARDWARE && !(INPUT|OUTPUT)) || (WFORMATTAG && dwFormatTag != pwfx->wFormatTag) ||
// cbwfx < ACM_METRIC_MAX_SIZE_FORMAT -> MMSYSERR_INVALPARAM)
#[win32_derive::dllexport]
pub fn acmFormatEnumA(
    ctx: &mut Context,
    had: u32,
    pafd: u32,
    fnCallback: u32,
    dwInstance: u32,
    fdwEnum: u32,
) -> u32 {
    let _ = dwInstance;
    if pafd == 0 || fnCallback == 0 {
        return MMSYSERR_INVALPARAM;
    }
    let Some(hdr) = crate::guest::user_bytes(&ctx.memory, pafd, 24) else {
        return MMSYSERR_INVALPARAM;
    };
    let cb_struct = read_u32_le(hdr, 0);
    let dw_format_tag = read_u32_le(hdr, 8);
    let fdw_support = read_u32_le(hdr, 12);
    let pwfx = read_u32_le(hdr, 16);
    let cbwfx = read_u32_le(hdr, 20);

    if cb_struct < SIZEOF_ACMFORMATDETAILSA {
        return MMSYSERR_INVALPARAM;
    }
    if fdw_support != 0 || pwfx == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if (fdwEnum & ACM_FORMATENUMF_HARDWARE) != 0
        && (fdwEnum & (ACM_FORMATENUMF_INPUT | ACM_FORMATENUMF_OUTPUT)) == 0
    {
        return MMSYSERR_INVALPARAM;
    }
    if (fdwEnum & ACM_FORMATENUMF_WFORMATTAG) != 0 {
        let Some(wfx_tag) = read_u16(ctx, pwfx) else {
            return MMSYSERR_INVALPARAM;
        };
        if dw_format_tag != u32::from(wfx_tag) {
            return MMSYSERR_INVALPARAM;
        }
    }
    if cbwfx < ACM_MAX_SIZE_FORMAT {
        return MMSYSERR_INVALPARAM;
    }
    if had != 0 {
        return MMSYSERR_INVALHANDLE;
    }
    if fdwEnum != 0 {
        crate::faked::hit_dyn(
            "faked",
            "msacm32",
            &format!("acmFormatEnumA: unhandled fdwEnum {fdwEnum:#x} (0 formats enumerated)"),
        );
    } else {
        crate::faked::faked!(
            "msacm32",
            "acmFormatEnumA: 0 formats enumerated (no external ACM drivers)"
        );
    }
    MMSYSERR_NOERROR
}

/// DriverProc: default ACM driver procedure handling standard `DRV_*` lifecycle messages.
// provenance: wine-informed dlls/msacm32/pcmconverter.c PCM_DriverProc
// Wine: dlls/msacm32/pcmconverter.c PCM_DriverProc (DRV_LOAD/ENABLE/DISABLE/FREE/QUERYCONFIGURE -> 1; DRV_INSTALL/REMOVE -> DRVCNF_RESTART)
#[win32_derive::dllexport]
pub fn DriverProc(
    _ctx: &mut Context,
    dwDevID: u32,
    hDriv: u32,
    wMsg: u32,
    dwParam1: u32,
    dwParam2: u32,
) -> i32 {
    let _ = (dwDevID, hDriv, dwParam1, dwParam2);
    match wMsg {
        DRV_LOAD | DRV_ENABLE | DRV_OPEN | DRV_CLOSE | DRV_DISABLE | DRV_FREE
        | DRV_QUERYCONFIGURE => 1,
        DRV_INSTALL | DRV_REMOVE => DRVCNF_RESTART,
        ACMDM_DRIVER_NOTIFY => MMSYSERR_NOERROR as i32,
        _ => {
            crate::faked::faked!("msacm32", "DriverProc: unhandled driver message returns 0");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acm_driver_and_format_enum_validation() {
        let mut ctx = crate::test_util::context();

        // acmDriverEnum
        assert_eq!(acmDriverEnum(&mut ctx, 0, 0, 0), MMSYSERR_INVALPARAM);
        assert_eq!(acmDriverEnum(&mut ctx, 0x1000, 0, 1), MMSYSERR_INVALFLAG);
        assert_eq!(
            acmDriverEnum(&mut ctx, 0x1000, 0, ACM_DRIVERENUMF_DISABLED),
            MMSYSERR_NOERROR
        );

        // acmDriverAddA
        assert_eq!(
            acmDriverAddA(&mut ctx, 0, 0, 0x1000, 0, 0),
            MMSYSERR_INVALPARAM
        );
        assert_eq!(
            acmDriverAddA(&mut ctx, 0x2000, 0, 0x1000, 0, 0x100),
            MMSYSERR_INVALFLAG
        );
        const ACM_DRIVERADDF_NAME: u32 = 0x0000_0001;
        assert_eq!(
            acmDriverAddA(
                &mut ctx,
                0x2000,
                0,
                0x1000,
                0,
                ACM_DRIVERADDF_NAME | ACM_DRIVERADDF_NOTIFYHWND
            ),
            MMSYSERR_INVALFLAG
        );
        assert_eq!(
            acmDriverAddA(
                &mut ctx,
                0x2000,
                0,
                0x1000,
                0,
                ACM_DRIVERADDF_FUNCTION | ACM_DRIVERADDF_NOTIFYHWND
            ),
            MMSYSERR_INVALFLAG
        );
        assert_eq!(
            acmDriverAddA(&mut ctx, 0x2000, 0, 0, 0, ACM_DRIVERADDF_FUNCTION),
            MMSYSERR_INVALPARAM
        );
        ctx.memory.write::<u32>(0x2000, 0xdead_beef);
        assert_eq!(
            acmDriverAddA(&mut ctx, 0x2000, 0, 0x1000, 0, ACM_DRIVERADDF_FUNCTION),
            MMSYSERR_NOTSUPPORTED
        );
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0);

        // acmDriverOpen / Close / DetailsA
        assert_eq!(acmDriverOpen(&mut ctx, 0, 1, 0), MMSYSERR_INVALPARAM);
        assert_eq!(acmDriverOpen(&mut ctx, 0x2000, 1, 1), MMSYSERR_INVALFLAG);
        ctx.memory.write::<u32>(0x2000, 0xdead_beef);
        assert_eq!(acmDriverOpen(&mut ctx, 0x2000, 1, 0), MMSYSERR_INVALHANDLE);
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0);

        assert_eq!(acmDriverClose(&mut ctx, 1, 1), MMSYSERR_INVALFLAG);
        assert_eq!(acmDriverClose(&mut ctx, 1, 0), MMSYSERR_INVALHANDLE);

        assert_eq!(acmDriverDetailsA(&mut ctx, 1, 0, 0), MMSYSERR_INVALPARAM);
        ctx.memory.write::<u32>(0x2100, 2);
        assert_eq!(
            acmDriverDetailsA(&mut ctx, 1, 0x2100, 0),
            MMSYSERR_INVALPARAM
        );
        ctx.memory.write::<u32>(0x2100, 512);
        assert_eq!(
            acmDriverDetailsA(&mut ctx, 1, 0x2100, 1),
            MMSYSERR_INVALFLAG
        );
        assert_eq!(
            acmDriverDetailsA(&mut ctx, 1, 0x2100, 0),
            MMSYSERR_INVALHANDLE
        );

        // acmFormatEnumA (N20: Wine dlls/msacm32/format.c:666-718 validation)
        let afd = 0x2200;
        let wfx = 0x2400;
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, 0, 0x1000, 0, 0),
            MMSYSERR_INVALPARAM
        );
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, afd, 0, 0, 0),
            MMSYSERR_INVALPARAM
        );
        ctx.memory.write::<[u32; 6]>(afd, [16, 0, 1, 0, wfx, 64]);
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, afd, 0x1000, 0, 0),
            MMSYSERR_INVALPARAM
        );
        // fdwSupport != 0 -> INVALPARAM
        ctx.memory
            .write::<[u32; 6]>(afd, [SIZEOF_ACMFORMATDETAILSA, 0, 1, 1, wfx, 64]);
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, afd, 0x1000, 0, 0),
            MMSYSERR_INVALPARAM
        );
        // pwfx == NULL -> INVALPARAM
        ctx.memory
            .write::<[u32; 6]>(afd, [SIZEOF_ACMFORMATDETAILSA, 0, 1, 0, 0, 64]);
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, afd, 0x1000, 0, 0),
            MMSYSERR_INVALPARAM
        );
        // cbwfx too small (< 64) -> INVALPARAM
        ctx.memory
            .write::<[u32; 6]>(afd, [SIZEOF_ACMFORMATDETAILSA, 0, 1, 0, wfx, 18]);
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, afd, 0x1000, 0, 0),
            MMSYSERR_INVALPARAM
        );
        // HARDWARE without INPUT/OUTPUT -> INVALPARAM
        ctx.memory
            .write::<[u32; 6]>(afd, [SIZEOF_ACMFORMATDETAILSA, 0, 1, 0, wfx, 64]);
        ctx.memory.write::<u16>(wfx, 1);
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, afd, 0x1000, 0, ACM_FORMATENUMF_HARDWARE),
            MMSYSERR_INVALPARAM
        );
        // WFORMATTAG with mismatched dwFormatTag vs pwfx->wFormatTag -> INVALPARAM
        ctx.memory.write::<u16>(wfx, 2);
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, afd, 0x1000, 0, ACM_FORMATENUMF_WFORMATTAG),
            MMSYSERR_INVALPARAM
        );
        // Matching WFORMATTAG succeeds and logs faked! for unhandled fdwEnum
        ctx.memory.write::<u16>(wfx, 1);
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, afd, 0x1000, 0, ACM_FORMATENUMF_WFORMATTAG),
            MMSYSERR_NOERROR
        );
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, what, _)| *area == "msacm32" && what.contains("fdwEnum"))
        );
        // Non-null had -> INVALHANDLE; valid had == 0 -> NOERROR
        assert_eq!(
            acmFormatEnumA(&mut ctx, 1, afd, 0x1000, 0, 0),
            MMSYSERR_INVALHANDLE
        );
        assert_eq!(
            acmFormatEnumA(&mut ctx, 0, afd, 0x1000, 0, 0),
            MMSYSERR_NOERROR
        );

        // DriverProc
        assert_eq!(DriverProc(&mut ctx, 0, 0, DRV_LOAD, 0, 0), 1);
        assert_eq!(DriverProc(&mut ctx, 0, 0, DRV_FREE, 0, 0), 1);
        assert_eq!(
            DriverProc(&mut ctx, 0, 0, DRV_INSTALL, 0, 0),
            DRVCNF_RESTART
        );
        assert_eq!(DriverProc(&mut ctx, 0, 0, ACMDM_DRIVER_NOTIFY, 0, 0), 0);
        assert_eq!(DriverProc(&mut ctx, 0, 0, 0x9999, 0, 0), 0);
    }
}
