//! TAPI (the modem menus): no telephony. The calls Diablo's demo makes answer as Wine 12's
//! tapi32 does (its own entries are stubs: lineInitialize, lineOpen and lineClose succeed,
//! lineGetDevCaps, lineGetID and lineMakeCall fail with LINEERR_OPERATIONFAILED, none sets the
//! last error), recorded by deusex-web tools/wineprobe/misccov_small.c. The rest answer as
//! Wine's stubs (dlls/tapi32/line.c), each a faked site.

#![allow(non_snake_case, unused_variables)]

use runtime::Context;

const LINEERR_OPERATIONFAILED: u32 = 0x8000_0048;
// include/tapi.h:89
const LINEERR_INVALPOINTER: u32 = 0x8000_0035;

/// lineInitialize: success with no lines. Wine's stub returns 0 and leaves both out-parameters
/// as they were; here the device count is written as 0, so a program that reads it without
/// setting it first never walks garbage devices (registered: we differ by doing more).
// provenance: wine-informed dlls/tapi32/line.c lineInitialize
// Wine: dlls/tapi32/line.c lineInitialize
#[win32_derive::dllexport]
pub fn lineInitialize(
    ctx: &mut Context,
    lphLineApp: u32,
    hInstance: u32,
    lpfnCallback: u32,
    lpszAppName: u32,
    lpdwNumDevs: u32,
) -> u32 {
    crate::faked::faked!(kind: "differs", "tapi32", "lineInitialize: no telephony; *lpdwNumDevs = 0 (Wine leaves it)");
    if lpdwNumDevs != 0 {
        ctx.memory.write::<u32>(lpdwNumDevs, 0);
    }
    0
}

/// lineOpen: 0, the line handle untouched (Wine's stub; there are no lines to open).
// provenance: wine-informed dlls/tapi32/line.c lineOpenA
// Wine: dlls/tapi32/line.c lineOpenA
#[win32_derive::dllexport]
pub fn lineOpen(
    _ctx: &mut Context,
    hLineApp: u32,
    dwDeviceID: u32,
    lphLine: u32,
    dwAPIVersion: u32,
    dwExtVersion: u32,
    dwCallbackInstance: u32,
    dwPrivileges: u32,
    dwMediaModes: u32,
    lpCallParams: u32,
) -> u32 {
    crate::faked::faked!(
        "tapi32",
        "lineOpen: succeeds without opening a line (as Wine's stub)"
    );
    0
}

/// lineClose: 0 (Wine's stub).
// provenance: wine-informed dlls/tapi32/line.c lineClose
// Wine: dlls/tapi32/line.c lineClose
#[win32_derive::dllexport]
pub fn lineClose(_ctx: &mut Context, hLine: u32) -> u32 {
    0
}

/// lineGetDevCaps: LINEERR_OPERATIONFAILED, the LINEDEVCAPS untouched.
// provenance: wine-informed dlls/tapi32/line.c lineGetDevCapsA
// Wine: dlls/tapi32/line.c lineGetDevCapsA
#[win32_derive::dllexport]
pub fn lineGetDevCaps(
    _ctx: &mut Context,
    hLineApp: u32,
    dwDeviceID: u32,
    dwAPIVersion: u32,
    dwExtVersion: u32,
    lpLineDevCaps: u32,
) -> u32 {
    LINEERR_OPERATIONFAILED
}

/// lineGetID: LINEERR_OPERATIONFAILED, the VARSTRING untouched.
// provenance: wine-informed dlls/tapi32/line.c lineGetIDA
// Wine: dlls/tapi32/line.c lineGetIDA
#[win32_derive::dllexport]
pub fn lineGetID(
    _ctx: &mut Context,
    hLine: u32,
    dwAddressID: u32,
    hCall: u32,
    dwSelect: u32,
    lpDeviceID: u32,
    lpszDeviceClass: u32,
) -> u32 {
    LINEERR_OPERATIONFAILED
}

/// lineMakeCall: LINEERR_OPERATIONFAILED, the call handle untouched.
// provenance: wine-informed dlls/tapi32/line.c lineMakeCallA
// Wine: dlls/tapi32/line.c lineMakeCallA
#[win32_derive::dllexport]
pub fn lineMakeCall(
    _ctx: &mut Context,
    hLine: u32,
    lphCall: u32,
    lpszDestAddress: u32,
    dwCountryCode: u32,
    lpCallParams: u32,
) -> u32 {
    LINEERR_OPERATIONFAILED
}

// Wine's stubs for the rest (FIXME, then a fixed answer), answered as Wine does; each is
// registered through faked! (nothing is done). Issue 1125: they failed with
// LINEERR_OPERATIONFAILED where Wine succeeds.

// provenance: wine-informed dlls/tapi32/line.c lineAnswer
// Wine: dlls/tapi32/line.c lineAnswer (FIXME stub: return 1)
#[win32_derive::dllexport]
pub fn lineAnswer(_ctx: &mut Context, hCall: u32, lpsUserUserInfo: u32, dwSize: u32) -> u32 {
    crate::faked::faked!(
        "tapi32",
        "lineAnswer: Wine's stub answer 1, nothing done (no telephony)"
    );
    1
}

// provenance: wine-informed dlls/tapi32/line.c lineDeallocateCall
// Wine: dlls/tapi32/line.c lineDeallocateCall (FIXME stub: return 0)
#[win32_derive::dllexport]
pub fn lineDeallocateCall(_ctx: &mut Context, hCall: u32) -> u32 {
    crate::faked::faked!(
        "tapi32",
        "lineDeallocateCall: Wine's stub answer 0, nothing done (no telephony)"
    );
    0
}

// provenance: wine-informed dlls/tapi32/line.c lineDrop
// Wine: dlls/tapi32/line.c lineDrop (FIXME stub: return 1)
#[win32_derive::dllexport]
pub fn lineDrop(_ctx: &mut Context, hCall: u32, lpsUserUserInfo: u32, dwSize: u32) -> u32 {
    crate::faked::faked!(
        "tapi32",
        "lineDrop: Wine's stub answer 1, nothing done (no telephony)"
    );
    1
}

// provenance: wine-informed dlls/tapi32/line.c lineGetCallStatus
// Wine: dlls/tapi32/line.c lineGetCallStatus (FIXME stub: return 0, the structure untouched)
#[win32_derive::dllexport]
pub fn lineGetCallStatus(_ctx: &mut Context, hCall: u32, lpCallStatus: u32) -> u32 {
    crate::faked::faked!(
        "tapi32",
        "lineGetCallStatus: Wine's stub answer 0, nothing done (no telephony)"
    );
    0
}

/// lineNegotiateAPIVersion: the highest version asked for, as Wine's stub negotiates it.
// provenance: wine-informed dlls/tapi32/line.c lineNegotiateAPIVersion
// Wine: dlls/tapi32/line.c lineNegotiateAPIVersion (*lpdwAPIVersion = dwAPIHighVersion; return 0)
#[win32_derive::dllexport]
pub fn lineNegotiateAPIVersion(
    ctx: &mut Context,
    hLineApp: u32,
    dwDeviceID: u32,
    dwAPILowVersion: u32,
    dwAPIHighVersion: u32,
    lpdwAPIVersion: u32,
    lpExtensionID: u32,
) -> u32 {
    // A NULL or unwritable out pointer is LINEERR_INVALPOINTER (Microsoft, lineNegotiateAPIVersion:
    // "One or more of the specified pointer parameters are invalid"; ticket 1259).
    if lpdwAPIVersion == 0
        || !crate::guest::write_user(
            &mut ctx.memory,
            lpdwAPIVersion,
            &dwAPIHighVersion.to_le_bytes(),
        )
    {
        crate::guest::bad_pointer("lineNegotiateAPIVersion", lpdwAPIVersion);
        return LINEERR_INVALPOINTER;
    }
    crate::faked::faked!(
        "tapi32",
        "lineNegotiateAPIVersion: Wine's stub answer 0, nothing done (no telephony)"
    );
    0
}

// provenance: wine-informed dlls/tapi32/line.c lineShutdown
// Wine: dlls/tapi32/line.c lineShutdown (FIXME stub: return 0)
#[win32_derive::dllexport]
pub fn lineShutdown(_ctx: &mut Context, hLineApp: u32) -> u32 {
    crate::faked::faked!(
        "tapi32",
        "lineShutdown: Wine's stub answer 0, nothing done (no telephony)"
    );
    0
}

// provenance: wine-informed dlls/tapi32/line.c lineTranslateAddressA
// Wine: dlls/tapi32/line.c lineTranslateAddressA (FIXME stub: return 0, no output written)
#[win32_derive::dllexport]
pub fn lineTranslateAddress(
    _ctx: &mut Context,
    hLineApp: u32,
    dwDeviceID: u32,
    dwAPIVersion: u32,
    lpszAddressIn: u32,
    dwCard: u32,
    dwTranslateOptions: u32,
    lpTranslateOutput: u32,
) -> u32 {
    crate::faked::faked!(
        "tapi32",
        "lineTranslateAddress: Wine's stub answer 0, nothing done (no telephony)"
    );
    0
}

#[cfg(test)]
mod stub_tests {
    use super::*;

    /// Wine's stub answers (dlls/tapi32/line.c): lineShutdown, lineDeallocateCall,
    /// lineGetCallStatus, lineTranslateAddress 0; lineAnswer, lineDrop 1;
    /// lineNegotiateAPIVersion 0 with the high version written. Each is a faked site.
    #[test]
    fn wine_stub_answers() {
        let mut ctx = crate::test_util::context();
        assert_eq!(lineShutdown(&mut ctx, 0x10), 0);
        assert_eq!(lineDeallocateCall(&mut ctx, 0x20), 0);
        assert_eq!(lineGetCallStatus(&mut ctx, 0x20, 0x2000), 0);
        assert_eq!(
            lineTranslateAddress(&mut ctx, 0x10, 0, 0x10004, 0x2000, 0, 0, 0x2100),
            0
        );
        assert_eq!(lineAnswer(&mut ctx, 0x20, 0, 0), 1);
        assert_eq!(lineDrop(&mut ctx, 0x20, 0, 0), 1);
        ctx.memory.write::<u32>(0x2200, 0xdead_beef);
        assert_eq!(
            lineNegotiateAPIVersion(&mut ctx, 0x10, 0, 0x10003, 0x20000, 0x2200, 0x2300),
            0
        );
        assert_eq!(ctx.memory.read::<u32>(0x2200), 0x20000);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, what, _)| *area == "tapi32"
                    && what.starts_with("lineShutdown: Wine's stub answer"))
        );
        // An out pointer that can't be written: LINEERR_INVALPOINTER.
        assert_eq!(
            lineNegotiateAPIVersion(&mut ctx, 0x10, 0, 0x10000, 0x20000, 0x10, 0),
            0x8000_0035
        );
    }
}

#[cfg(test)]
mod wine_tests {
    // Expected values: deusex-web tools/wineprobe/misccov_small.wine.txt (Wine 12's tapi32).
    // provenance: clean tools/wineprobe/misccov_small.c (Wine 12 run outputs)
    use crate::kernel32::{GetLastError, set_last_error};
    use crate::test_util::context;

    #[test]
    fn line_calls_as_wine() {
        let mut ctx = context();
        let (app, devs, line, call, caps, var) = (0x2000, 0x2004, 0x2008, 0x200c, 0x2100, 0x2200);
        for (at, v) in [
            (app, 0x5555),
            (devs, 0x6666),
            (line, 0x7777),
            (call, 0x8888),
        ] {
            ctx.memory.write::<u32>(at, v);
        }
        ctx.memory[caps..][..256].fill(0x55);
        ctx.memory.write::<u32>(caps, 256);
        ctx.memory[var..][..64].fill(0x55);
        ctx.memory.write::<u32>(var, 64);
        set_last_error(0xdeadbeef);
        // "lineInitialize: 0 app 0x5555 devs 0x6666 err 0xdeadbeef" (the count: ours is 0, the
        // registered difference).
        assert_eq!(
            super::lineInitialize(&mut ctx, app, 0x400000, 0x401000, 0x3000, devs),
            0
        );
        assert_eq!(ctx.memory.read::<u32>(app), 0x5555);
        assert_eq!(ctx.memory.read::<u32>(devs), 0);
        // "lineGetDevCaps: 0x80000048 total 0x100 needed 0x55555555 used 0x55555555".
        assert_eq!(
            super::lineGetDevCaps(&mut ctx, 0x5555, 0, 0x10004, 0, caps),
            0x8000_0048
        );
        assert_eq!(
            ctx.memory.read::<[u32; 3]>(caps),
            [0x100, 0x5555_5555, 0x5555_5555]
        );
        // "lineOpen: 0 line 0x7777".
        assert_eq!(
            super::lineOpen(&mut ctx, 0x5555, 0, line, 0x10004, 0, 0, 1, 4, 0),
            0
        );
        assert_eq!(ctx.memory.read::<u32>(line), 0x7777);
        // "lineGetID: 0x80000048 total 0x40 needed 0x55555555".
        assert_eq!(
            super::lineGetID(&mut ctx, 0x7777, 0, 0, 0, var, 0x3000),
            0x8000_0048
        );
        assert_eq!(ctx.memory.read::<[u32; 2]>(var), [0x40, 0x5555_5555]);
        // "lineMakeCall: 0x80000048 call 0x8888".
        assert_eq!(
            super::lineMakeCall(&mut ctx, 0x7777, call, 0x3000, 0, 0),
            0x8000_0048
        );
        assert_eq!(ctx.memory.read::<u32>(call), 0x8888);
        // "lineClose: 0", "lineClose(0): 0".
        assert_eq!(super::lineClose(&mut ctx, 0x7777), 0);
        assert_eq!(super::lineClose(&mut ctx, 0), 0);
        // "err 0xdeadbeef" after each: none sets the last error.
        assert_eq!(GetLastError(&mut ctx), 0xdeadbeef);
    }
}

#[cfg(test)]
#[path = "tests_tapi32.rs"]
mod tests_tapi32;
