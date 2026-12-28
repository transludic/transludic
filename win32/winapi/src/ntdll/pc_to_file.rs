// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! ntdll's export of RtlPcToFileHeader (kernel32's is the same function).

#![allow(non_snake_case)]

use runtime::Context;

use crate::Uptr;

/// The base of the module whose image holds `PcValue`, also stored in *BaseOfImage.
///
/// Wine: the recorded rows "RtlPcToFileHeader ..." (the probe calls ntdll's export).
#[win32_derive::dllexport]
pub fn RtlPcToFileHeader(ctx: &mut Context, PcValue: Uptr, BaseOfImage: u32) -> u32 {
    crate::kernel32::RtlPcToFileHeader(ctx, PcValue, BaseOfImage)
}
