// provenance-begin: wine-data/fact dlls/oleacc/oleacc.spec (export names, argument counts) (borderline: see plans/PROVENANCE_INVENTORY.md)
//! Active Accessibility: not provided (statically linked MFC imports it).

use runtime::Context;

#[win32_derive::dllexport]
pub fn CreateStdAccessibleObject(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!(
        "oleacc!CreateStdAccessibleObject",
        0x80004005u32,
        a0,
        a1,
        a2,
        a3
    )
}

#[win32_derive::dllexport]
pub fn LresultFromObject(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("oleacc!LresultFromObject", 0x0u32, a0, a1, a2)
}
// provenance-end
