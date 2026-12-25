//! Functions winapi doesn't implement (generated from Wine's .spec argument lists for
//! Warcraft II Remastered's imports): each reports the call and returns its failure
//! value, or succeeds silently where doing nothing is right.
// provenance-file: wine-data/fact wine-12.0-rc1 dlls/gdi32/gdi32.spec (export names and argument counts)

#![allow(non_snake_case)]

use runtime::Context;

// Wine: dlls/gdi32/icm.c GetICMProfileW (not implemented here: unimplemented_call reports it)
#[win32_derive::dllexport(nolock)]
pub fn GetICMProfileW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetICMProfileW", 0x0u32, a0, a1, a2)
}
