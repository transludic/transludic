//! Functions winapi doesn't implement (generated from Wine's .spec argument lists for
//! Warcraft II Remastered's imports): each reports the call and returns its failure
//! value, or succeeds silently where doing nothing is right.

#![allow(non_snake_case)]

use runtime::Context;

#[win32_derive::dllexport]
pub fn waveOutGetDevCapsW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveOutGetDevCapsW", 0x2u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn waveOutGetErrorTextW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("winmm!waveOutGetErrorTextW", 0x6u32, a0, a1, a2)
}
