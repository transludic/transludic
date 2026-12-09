//! TAPI (the modem menus): no telephony; every call fails with LINEERR_OPERATIONUNAVAIL.

#![allow(non_snake_case)]

use runtime::Context;

// provenance-begin: wine-data/fact dlls/tapi32/tapi32.spec (export names, argument counts)
// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn lineAnswer(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineAnswer", 0x80000048u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn lineClose(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineClose", 0x80000048u32, a0)
}

#[win32_derive::dllexport]
pub fn lineDeallocateCall(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineDeallocateCall", 0x80000048u32, a0)
}

#[win32_derive::dllexport]
pub fn lineDrop(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineDrop", 0x80000048u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn lineGetCallStatus(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineGetCallStatus", 0x80000048u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn lineGetDevCaps(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineGetDevCaps", 0x80000048u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn lineGetID(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32, a5: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineGetID", 0x80000048u32, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn lineInitialize(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineInitialize", 0x80000048u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn lineMakeCall(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineMakeCall", 0x80000048u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn lineNegotiateAPIVersion(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) -> u32 {
    crate::unimplemented_call!(
        "tapi32!lineNegotiateAPIVersion",
        0x80000048u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5
    )
}

#[win32_derive::dllexport]
pub fn lineOpen(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
    a8: u32,
) -> u32 {
    crate::unimplemented_call!(
        "tapi32!lineOpen",
        0x80000048u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        a8
    )
}

#[win32_derive::dllexport]
pub fn lineShutdown(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("tapi32!lineShutdown", 0x80000048u32, a0)
}

#[win32_derive::dllexport]
pub fn lineTranslateAddress(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
) -> u32 {
    crate::unimplemented_call!(
        "tapi32!lineTranslateAddress",
        0x80000048u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6
    )
}
// provenance-end
