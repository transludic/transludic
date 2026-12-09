//! Functions winapi doesn't implement (generated from Wine's .spec argument lists for
//! Warcraft II Remastered's imports): each reports the call and returns its failure
//! value, or succeeds silently where doing nothing is right.
// provenance-file: wine-data/fact wine-12.0-rc1 dlls/winmm/winmm.spec (export names and argument counts)

#![allow(non_snake_case)]

use runtime::Context;

#[win32_derive::dllexport]
pub fn waveInAddBuffer(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveInAddBuffer", 0x6u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn waveInClose(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveInClose", 0x6u32, a0)
}

#[win32_derive::dllexport]
pub fn waveInGetDevCapsW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveInGetDevCapsW", 0x6u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn waveInGetNumDevs(_ctx: &mut Context) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn waveInOpen(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32, a5: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveInOpen", 0x6u32, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn waveInPrepareHeader(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveInPrepareHeader", 0x6u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn waveInReset(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveInReset", 0x6u32, a0)
}

#[win32_derive::dllexport]
pub fn waveInStart(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveInStart", 0x6u32, a0)
}

#[win32_derive::dllexport]
pub fn waveInUnprepareHeader(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveInUnprepareHeader", 0x6u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn waveOutGetDevCapsW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveOutGetDevCapsW", 0x2u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn waveOutGetErrorTextW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveOutGetErrorTextW", 0x6u32, a0, a1, a2)
}
