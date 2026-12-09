// provenance-begin: wine-data/fact dlls/glu32/glu32.spec (export names, argument counts) (borderline: see plans/PROVENANCE_INVENTORY.md)
//! GLU's quadrics (id Tech 4's debug drawing of light spheres): not provided.

use runtime::Context;

#[win32_derive::dllexport]
pub fn gluNewQuadric(_ctx: &mut Context) -> u32 {
    crate::unimplemented_call!("glu32!gluNewQuadric", 0x0u32)
}

#[win32_derive::dllexport]
pub fn gluDeleteQuadric(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("glu32!gluDeleteQuadric", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn gluSphere(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("glu32!gluSphere", 0x0u32, a0, a1, a2, a3, a4)
}
// provenance-end
